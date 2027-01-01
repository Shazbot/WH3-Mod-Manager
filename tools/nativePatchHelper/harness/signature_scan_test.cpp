// Checks signature_scan.h against a naive search on plain buffers.
//   signature_scan_test                      the tests
//   signature_scan_test <exe> <patterns>     scans a PE file's executable sections (one pattern per line) and times it
#include "../signature_scan.h"

#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <iterator>
#include <random>
#include <sstream>
#include <stdexcept>
#include <string>

using signature_scan::kTaskBytes;
using signature_scan::Match;
using signature_scan::Pattern;
using signature_scan::Run;

namespace {

int failures = 0;
#define CHECK(condition, ...) \
  do { if (!(condition)) { failures++; std::printf("FAILED line %d: ", __LINE__); std::printf(__VA_ARGS__); std::printf("\n"); } } while (false)

struct Gap { uint64_t begin; uint64_t end; };

// A buffer addressed from `kBase`; reads touching an unreadable gap fail, and reads outside the buffer are test failures.
constexpr uint64_t kBase = 0x140000000ull;
struct Memory {
  std::vector<uint8_t> bytes;
  std::vector<Gap> unreadable;
  signature_scan::Read reader() const {
    return [this](uint64_t address, uint8_t* target, size_t size) {
      if (address < kBase || address - kBase + size > bytes.size() || size == 0) {
        std::printf("FAILED: read outside the buffer\n");
        std::abort();
      }
      const uint64_t offset = address - kBase;
      for (const Gap& gap : unreadable) {
        if (offset < gap.end && offset + size > gap.begin) return false;
      }
      std::memcpy(target, bytes.data() + offset, size);
      return true;
    };
  }
};

// The reference: every start of every run, no tasks, no anchors.
std::vector<Match> naive(const Memory& memory, const std::vector<Pattern>& patterns, const std::vector<Run>& runs) {
  std::vector<Match> matches(patterns.size());
  for (const Run& run : runs) {
    for (const size_t index : run.patterns) {
      const Pattern& pattern = patterns[index];
      Match& match = matches[index];
      for (uint64_t at = 0; match.count < 2 && at + pattern.size() <= run.size; at++) {
        const uint8_t* data = memory.bytes.data() + (run.start - kBase) + at;
        size_t byte = 0;
        while (byte < pattern.size() && (pattern[byte] < 0 || data[byte] == pattern[byte])) byte++;
        if (byte == pattern.size()) {
          match.count++;
          match.address = run.start + at;
        }
      }
    }
  }
  return matches;
}

std::vector<size_t> all(const std::vector<Pattern>& patterns) {
  std::vector<size_t> result(patterns.size());
  for (size_t index = 0; index < result.size(); index++) result[index] = index;
  return result;
}

void compare(const char* name, const Memory& memory, const std::vector<Pattern>& patterns, const std::vector<Run>& runs,
    const std::vector<Match>& expected) {
  for (const unsigned threads : {1u, 4u}) {
    const std::vector<Match> actual = signature_scan::scan(patterns, runs, memory.reader(), threads);
    for (size_t index = 0; index < patterns.size(); index++) {
      CHECK(actual[index].count == expected[index].count, "%s, %u threads, pattern %zu (length %zu): count %u, expected %u",
          name, threads, index, patterns[index].size(), actual[index].count, expected[index].count);
      CHECK(expected[index].count != 1 || actual[index].address == expected[index].address, "%s, %u threads, pattern %zu: wrong address",
          name, threads, index);
    }
  }
}

std::vector<uint8_t> randomBytes(size_t size, std::mt19937& random, bool codeLike) {
  static const uint8_t common[] = {0x00, 0x48, 0x8b, 0x89, 0xcc, 0xff, 0x0f, 0x24};
  std::vector<uint8_t> result(size);
  for (uint8_t& byte : result) {
    const uint32_t value = random();
    byte = codeLike && (value & 0x100) ? common[value % std::size(common)] : static_cast<uint8_t>(value);
  }
  return result;
}

// A pattern copied from `offset` of the buffer, with wildcards.
Pattern cut(const Memory& memory, size_t offset, size_t length, std::mt19937& random, unsigned wildcardPercent) {
  Pattern pattern(memory.bytes.begin() + offset, memory.bytes.begin() + offset + length);
  for (size_t index = 0; index < length; index++) {
    if (random() % 100 < wildcardPercent) pattern[index] = -1;
  }
  pattern[random() % length] = memory.bytes[offset];
  for (size_t index = 0; index < length; index++) {
    if (pattern[index] >= 0) pattern[index] = memory.bytes[offset + index];
  }
  return pattern;
}

void randomCases() {
  std::mt19937 random(1234);
  for (int round = 0; round < 6; round++) {
    Memory memory;
    memory.bytes = randomBytes(3 * kTaskBytes + 12345, random, round % 2 == 0);
    // Two adjacent runs (never joined by the scanner: that is the caller's job), a gap, then a last run.
    const uint64_t first = kTaskBytes + 777, second = kTaskBytes, gapStart = first + second, gapEnd = gapStart + 4096;
    std::vector<size_t> offsets = {0, first - 3, first, gapStart - 9, gapStart - 4, gapEnd, memory.bytes.size() - 24,
        kTaskBytes - 1, kTaskBytes - 20, kTaskBytes, first + kTaskBytes - 30};
    for (int extra = 0; extra < 12; extra++) offsets.push_back(random() % (memory.bytes.size() - 5000));
    std::vector<Pattern> patterns;
    for (const size_t offset : offsets) patterns.push_back(cut(memory, offset, 1 + random() % 24, random, round * 10));
    patterns.push_back(cut(memory, memory.bytes.size() - 24, 24, random, 20));  // ends on the last byte
    patterns.push_back(cut(memory, kTaskBytes - 2000, 4096, random, 30));       // the longest, over a task boundary
    patterns.push_back(cut(memory, 100, 17, random, 0));
    patterns.push_back({-1, -1, memory.bytes[5002], -1});                       // one fixed byte, ambiguous
    patterns.push_back({0xde, 0xad, 0xbe, 0xef, 0x13, 0x37, 0x42, 0x24});       // absent
    const std::vector<Run> runs = {{kBase, first, all(patterns)}, {kBase + first, second, all(patterns)},
        {kBase + gapEnd, memory.bytes.size() - gapEnd, all(patterns)}};
    compare("random", memory, patterns, runs, naive(memory, patterns, runs));
  }
}

// Exact expectations, on a zeroed buffer with markers planted where the task split could lose or double them.
void plantedCases() {
  Memory memory;
  memory.bytes.assign(3 * kTaskBytes, 0);
  std::vector<Pattern> patterns;
  std::vector<Match> expected;
  int marker = 0;
  const auto plant = [&](std::vector<size_t> offsets, unsigned count, size_t length = 8) {
    marker++;
    Pattern pattern(length);
    for (size_t index = 0; index < length; index++) pattern[index] = 0x11 + ((marker * 7 + static_cast<int>(index)) % 200);
    pattern[0] = marker;
    for (const size_t offset : offsets) {
      for (size_t index = 0; index < length; index++) memory.bytes[offset + index] = static_cast<uint8_t>(pattern[index]);
    }
    patterns.push_back(pattern);
    expected.push_back({count, count == 1 ? kBase + offsets.front() : 0});
  };
  plant({0}, 1);                                      // start of the run
  plant({memory.bytes.size() - 8}, 1);                // end of the run
  plant({kTaskBytes - 4}, 1);                         // straddles a task boundary
  plant({2 * kTaskBytes - 1}, 1, 40);                 // starts on a task's last byte
  plant({kTaskBytes + 100}, 1);                       // only once, although the previous task's overlap reaches it
  plant({kTaskBytes + 200, 2 * kTaskBytes + 200}, 2);
  plant({5000, 6000, 7000}, 2);
  plant({}, 0);
  patterns.push_back({-1, -1, 9, -1});                // leading and trailing wildcards, one fixed byte
  expected.push_back({0, 0});
  compare("planted", memory, patterns, {{kBase, memory.bytes.size(), all(patterns)}}, expected);

  // The same markers, searched in runs that split one of them: no match crosses a run.
  const std::vector<Run> split = {{kBase, kTaskBytes, all(patterns)}, {kBase + kTaskBytes, 2 * kTaskBytes, all(patterns)}};
  std::vector<Match> splitExpected = expected;
  splitExpected[2] = {0, 0};
  compare("split runs", memory, patterns, split, splitExpected);

  // A failed overlap read keeps the body's matches; a failed body read skips that task only.
  memory.unreadable = {{kTaskBytes + 20, kTaskBytes + 21}};  // in the second body and the first overlap
  std::vector<Match> failedExpected = expected;
  failedExpected[2] = {0, 0};         // needs the overlap into the unreadable task
  failedExpected[3] = {0, 0};         // starts in the unreadable task
  failedExpected[4] = {0, 0};         // in the unreadable task
  failedExpected[5] = {1, kBase + 2 * kTaskBytes + 200};
  compare("failed reads", memory, patterns, {{kBase, memory.bytes.size(), all(patterns)}}, failedExpected);
}

void smallCases() {
  Memory memory;
  memory.bytes = {1, 2, 3, 4, 5};
  const std::vector<Pattern> patterns = {{1, 2, 3, 4, 5}, {5}, {1, 2, 3, 4, 5, 6}, {4, -1}, {5, -1}};
  const std::vector<Run> runs = {{kBase, 5, all(patterns)}};
  compare("small", memory, patterns, runs, naive(memory, patterns, runs));
  compare("no runs", memory, patterns, {}, std::vector<Match>(patterns.size()));

  bool thrown = false;
  try {
    signature_scan::scan(patterns, runs, [](uint64_t, uint8_t*, size_t) -> bool { throw std::runtime_error("boom"); }, 4);
  } catch (const std::exception&) { thrown = true; }
  CHECK(thrown, "a read exception must reach the caller");
}

template <typename T> T readAt(const std::vector<uint8_t>& data, size_t offset) {
  T value{};
  if (offset + sizeof(T) > data.size()) { std::printf("truncated PE file\n"); std::exit(2); }
  std::memcpy(&value, data.data() + offset, sizeof(T));
  return value;
}

int scanFile(const char* exePath, const char* patternPath) {
  std::ifstream exe(exePath, std::ios::binary);
  std::ifstream list(patternPath);
  if (!exe || !list) { std::printf("could not open the input files\n"); return 2; }
  const std::vector<uint8_t> file((std::istreambuf_iterator<char>(exe)), std::istreambuf_iterator<char>());
  std::vector<Pattern> patterns;
  for (std::string line; std::getline(list, line);) {
    std::istringstream tokens(line);
    Pattern pattern;
    for (std::string token; tokens >> token;) pattern.push_back(token == "??" ? -1 : std::stoi(token, nullptr, 16));
    if (!pattern.empty()) patterns.push_back(std::move(pattern));
  }
  const size_t peOffset = readAt<uint32_t>(file, 0x3c);
  const uint16_t sectionCount = readAt<uint16_t>(file, peOffset + 6);
  const size_t sectionTable = peOffset + 24 + readAt<uint16_t>(file, peOffset + 20);
  // Addresses are RVAs; each executable section is one run, read from its raw data.
  struct Section { uint64_t rva; uint64_t size; size_t raw; };
  std::vector<Section> sections;
  std::vector<Run> runs;
  uint64_t total = 0;
  for (size_t index = 0; index < sectionCount; index++) {
    const size_t header = sectionTable + 40 * index;
    if ((readAt<uint32_t>(file, header + 36) & 0x20000000u) == 0) continue;  // IMAGE_SCN_MEM_EXECUTE
    const Section section{readAt<uint32_t>(file, header + 12),
        std::min(readAt<uint32_t>(file, header + 8), readAt<uint32_t>(file, header + 16)), readAt<uint32_t>(file, header + 20)};
    if (section.raw + section.size > file.size()) { std::printf("truncated PE section\n"); return 2; }
    sections.push_back(section);
    runs.push_back({section.rva, section.size, all(patterns)});
    total += section.size;
  }
  const auto started = std::chrono::steady_clock::now();
  const std::vector<Match> matches = signature_scan::scan(patterns, runs, [&](uint64_t address, uint8_t* target, size_t size) {
    for (const Section& section : sections) {
      if (address >= section.rva && address + size <= section.rva + section.size) {
        std::memcpy(target, file.data() + section.raw + (address - section.rva), size);
        return true;
      }
    }
    return false;
  });
  const auto elapsed = std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now() - started).count();
  unsigned unique = 0;
  for (size_t index = 0; index < matches.size(); index++) {
    unique += matches[index].count == 1;
    std::printf("%zu: count %u, rva 0x%llx\n", index, matches[index].count, static_cast<unsigned long long>(matches[index].address));
  }
  std::printf("%zu patterns, %u with exactly one match; %llu executable bytes scanned in %lld ms (%u hardware threads)\n",
      patterns.size(), unique, static_cast<unsigned long long>(total), static_cast<long long>(elapsed), std::thread::hardware_concurrency());
  return unique == patterns.size() ? 0 : 1;
}

}  // namespace

int main(int argc, char** argv) {
  if (argc == 3) return scanFile(argv[1], argv[2]);
  smallCases();
  plantedCases();
  randomCases();
  if (failures) { std::printf("Signature scan tests: %d failures.\n", failures); return 1; }
  std::printf("Signature scan tests passed.\n");
  return 0;
}
