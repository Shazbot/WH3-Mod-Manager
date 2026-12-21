export function steamCollectionId(input: string): string {
  const value = input.trim();
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    throw new Error("Invalid Steam collection URL");
  }
  if (
    !["http:", "https:"].includes(url.protocol) ||
    url.hostname.toLowerCase() !== "steamcommunity.com" ||
    url.port !== "" ||
    url.username ||
    url.password ||
    !/^\/sharedfiles\/filedetails\/?$/.test(url.pathname)
  )
    throw new Error("Invalid Steam collection URL");
  const ids = url.searchParams.getAll("id");
  if (ids.length !== 1 || !/^[0-9]+$/.test(ids[0])) throw new Error("Invalid Steam collection id");
  return ids[0];
}
