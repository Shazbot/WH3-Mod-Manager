/** A child of a folder in the vanilla pack tree. The index itself is built and searched by the Rust backend. */
export interface VanillaPackTreeChild {
  path: string;
  isBranch: boolean;
}
