// Finds many byte signatures in one pass over memory. Independent of the target process: the caller passes the runs of
// readable memory and a read callback, so the harness runs it on plain buffers.
#pragma once

#include <emmintrin.h>
#include <algorithm>
#include <atomic>
#include <bit>
#include <cstddef>
#include <cstdint>
#include <exception>
#include <functional>
#include <mutex>
#include <thread>
#include <vector>

namespace signature_scan {

// Match start addresses handled by one task.
constexpr size_t kTaskBytes = 1024 * 1024;
constexpr unsigned kMaxThreads = 4;

using Pattern = std::vector<int>;  // a byte value, or -1 for a wildcard; at least one byte is fixed
// A contiguous readable range and the indices of the patterns searched in it. A match never leaves its run.
struct Run { uint64_t start; uint64_t size; std::vector<size_t> patterns; };
struct Match { unsigned count = 0; uint64_t address = 0; };  // count is capped at 2; address is set when it is 1
// Must read all of the range or return false, and be callable from several threads.
using Read = std::function<bool(uint64_t address, uint8_t* target, size_t size)>;

namespace detail {

// How common a byte is in x64 code: anchors prefer the lowest.
inline int commonness(int byte) {
  switch (byte) {
    case 0x00: return 10;
    case 0x48: return 9;
    case 0x8b: return 8;
    case 0x89: case 0xff: return 7;
    case 0xcc: return 6;
    case 0x0f: case 0x24: return 5;
    case 0x4c: case 0x8d: case 0x44: case 0xe8: return 4;
    case 0x01: case 0x41: case 0x49: case 0x83: case 0xc0: return 3;
    case 0x40: case 0x45: case 0x4d: case 0x85: case 0xc3: case 0xc7: return 2;
    default: return 0;
  }
}

struct Compiled {
  size_t length = 0;
  std::vector<size_t> fixed;
  std::vector<uint8_t> values;
  size_t first = 0, second = 0;  // anchor offsets; equal when only one byte is fixed
  uint8_t firstByte = 0, secondByte = 0;
};

inline Compiled compile(const Pattern& pattern) {
  Compiled result;
  result.length = pattern.size();
  for (size_t index = 0; index < pattern.size(); index++) {
    if (pattern[index] < 0) continue;
    result.fixed.push_back(index);
    result.values.push_back(static_cast<uint8_t>(pattern[index]));
  }
  if (result.fixed.empty()) return result;
  std::vector<size_t> ranked = result.fixed;
  std::stable_sort(ranked.begin(), ranked.end(), [&](size_t a, size_t b) { return commonness(pattern[a]) < commonness(pattern[b]); });
  result.first = ranked[0];
  result.second = ranked.size() > 1 ? ranked[1] : ranked[0];
  result.firstByte = static_cast<uint8_t>(pattern[result.first]);
  result.secondByte = static_cast<uint8_t>(pattern[result.second]);
  return result;
}

struct Found {
  std::atomic<unsigned> count{0};
  std::atomic<uint64_t> address{0};
};

// Counts the matches that start in the first `body` bytes of `data`; `size` is all that may be read.
inline void scanBuffer(const Compiled& pattern, const uint8_t* data, size_t size, size_t body, uint64_t base, Found& found) {
  if (pattern.fixed.empty() || pattern.length > size || found.count.load(std::memory_order_relaxed) > 1) return;
  const size_t starts = std::min(body, size - pattern.length + 1);
  // Returns true once the pattern is known to be ambiguous.
  const auto check = [&](size_t at) {
    for (size_t index = 0; index < pattern.fixed.size(); index++) {
      if (data[at + pattern.fixed[index]] != pattern.values[index]) return false;
    }
    const unsigned before = found.count.fetch_add(1);
    if (before == 0) found.address.store(base + at);
    return before != 0;
  };
  const __m128i first = _mm_set1_epi8(static_cast<char>(pattern.firstByte));
  const __m128i second = _mm_set1_epi8(static_cast<char>(pattern.secondByte));
  size_t at = 0;
  // Both loads stay inside the buffer: at + 15 is a valid start, and each anchor is inside the pattern.
  for (; at + 16 <= starts; at += 16) {
    const __m128i a = _mm_loadu_si128(reinterpret_cast<const __m128i*>(data + at + pattern.first));
    const __m128i b = _mm_loadu_si128(reinterpret_cast<const __m128i*>(data + at + pattern.second));
    unsigned mask = static_cast<unsigned>(_mm_movemask_epi8(_mm_and_si128(_mm_cmpeq_epi8(a, first), _mm_cmpeq_epi8(b, second))));
    for (; mask != 0; mask &= mask - 1) {
      if (check(at + static_cast<size_t>(std::countr_zero(mask)))) return;
    }
  }
  for (; at < starts; at++) {
    if (check(at)) return;
  }
}

}  // namespace detail

// `threads` 0 picks min(hardware threads, kMaxThreads). The calling thread is one of them.
inline std::vector<Match> scan(const std::vector<Pattern>& patterns, const std::vector<Run>& runs, const Read& read, unsigned threads = 0) {
  std::vector<detail::Compiled> compiled;
  compiled.reserve(patterns.size());
  for (const Pattern& pattern : patterns) compiled.push_back(detail::compile(pattern));

  struct Task { const Run* run; uint64_t offset; size_t longest; };
  std::vector<Task> tasks;
  for (const Run& run : runs) {
    size_t longest = 0;
    for (const size_t index : run.patterns) longest = std::max(longest, compiled[index].length);
    if (longest == 0) continue;
    for (uint64_t offset = 0; offset < run.size; offset += kTaskBytes) tasks.push_back({&run, offset, longest});
  }

  std::vector<detail::Found> found(patterns.size());
  std::atomic<size_t> next{0};
  std::atomic<bool> stop{false};
  std::mutex failureMutex;
  std::exception_ptr failure;
  const auto work = [&]() noexcept {
    try {
      std::vector<uint8_t> buffer;
      for (size_t taken = next.fetch_add(1); taken < tasks.size() && !stop.load(); taken = next.fetch_add(1)) {
        const Task& task = tasks[taken];
        const uint64_t address = task.run->start + task.offset;
        const uint64_t remaining = task.run->size - task.offset;
        const size_t body = static_cast<size_t>(std::min<uint64_t>(kTaskBytes, remaining));
        const size_t overlap = static_cast<size_t>(std::min<uint64_t>(task.longest - 1, remaining - body));
        buffer.resize(body + overlap);
        if (!read(address, buffer.data(), body)) continue;
        const bool extended = overlap != 0 && read(address + body, buffer.data() + body, overlap);
        const size_t size = extended ? body + overlap : body;
        for (const size_t index : task.run->patterns) detail::scanBuffer(compiled[index], buffer.data(), size, body, address, found[index]);
      }
    } catch (...) {
      const std::lock_guard<std::mutex> lock(failureMutex);
      if (!failure) failure = std::current_exception();
      stop.store(true);
    }
  };

  if (threads == 0) threads = std::min(std::thread::hardware_concurrency(), kMaxThreads);
  const size_t wanted = std::min<size_t>(std::max(threads, 1u), tasks.size());
  std::vector<std::thread> workers;
  workers.reserve(wanted);
  while (workers.size() + 1 < wanted) {
    try { workers.emplace_back(work); } catch (const std::exception&) { break; }
  }
  work();
  for (std::thread& worker : workers) worker.join();
  if (failure) std::rethrow_exception(failure);

  std::vector<Match> matches(patterns.size());
  for (size_t index = 0; index < patterns.size(); index++) {
    matches[index] = {std::min(found[index].count.load(), 2u), found[index].address.load()};
  }
  return matches;
}

}  // namespace signature_scan
