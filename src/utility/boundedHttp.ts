export interface BoundedHttpResponse {
  status: number;
  headers: Headers;
  bytes: Uint8Array;
  ok: boolean;
}

/** Fixed-origin HTTPS fetch with one wall clock timeout across redirects and decoded streaming body reads. */
export async function boundedHttpsRequest(
  input: string | URL,
  init: RequestInit,
  maxBytes: number,
  timeoutMs: number,
  fetchImpl: typeof fetch = fetch,
): Promise<BoundedHttpResponse> {
  const first = new URL(input);
  if (first.protocol !== "https:" || first.username || first.password)
    throw new Error("Expected a credential-free HTTPS URL");
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(new Error("HTTP request timed out")), timeoutMs);
  let target = first;
  let method = init.method ?? "GET";
  let body = init.body;
  const headers = new Headers(init.headers);
  headers.set("accept-encoding", "identity");
  try {
    let response: Response;
    for (let redirects = 0; ; redirects++) {
      response = await fetchImpl(target, {
        ...init,
        method,
        body,
        headers,
        redirect: "manual",
        signal: controller.signal,
      });
      if (response.status < 300 || response.status >= 400) break;
      const location = response.headers.get("location");
      await response.body?.cancel();
      if (!location || redirects >= 5) throw new Error("HTTP redirect limit exceeded");
      if (
        (response.status === 301 || response.status === 302 || response.status === 303) &&
        method.toUpperCase() !== "GET" &&
        method.toUpperCase() !== "HEAD"
      ) {
        method = "GET";
        body = undefined;
        headers.delete("content-type");
      }
      const next = new URL(location, target);
      if (next.origin !== first.origin || next.protocol !== "https:" || next.username || next.password)
        throw new Error("HTTP redirect left its HTTPS origin");
      target = next;
    }
    const encoding = response.headers.get("content-encoding");
    if (encoding && encoding.toLowerCase() !== "identity")
      throw new Error("HTTP server returned a compressed response despite requesting identity encoding");
    const chunks: Uint8Array[] = [];
    let size = 0;
    const reader = response.body?.getReader();
    if (reader) {
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;
          size += value.byteLength;
          if (size > maxBytes) throw new Error("HTTP response exceeded its size limit");
          chunks.push(value);
        }
      } catch (error) {
        await reader.cancel(error).catch(() => undefined);
        throw error;
      } finally {
        reader.releaseLock();
      }
    }
    const bytes = new Uint8Array(size);
    let offset = 0;
    for (const chunk of chunks) {
      bytes.set(chunk, offset);
      offset += chunk.byteLength;
    }
    return { status: response.status, headers: response.headers, bytes, ok: response.ok };
  } finally {
    clearTimeout(timeout);
  }
}
