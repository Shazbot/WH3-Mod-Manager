import * as fs from "fs";
import BaseBinaryFile from "binary-file";

// binary-file's open() never rejects (a failed open leaves the promise pending) and close() hangs when
// nothing was opened, so a missing file would hang callers forever. This wrapper fixes only those two.
interface BinaryFileInternals {
  path: string;
  mode: fs.OpenMode;
  fd: number | undefined;
}

export default class BinaryFile extends BaseBinaryFile {
  private get internals() {
    return this as unknown as BinaryFileInternals;
  }

  override open(): Promise<void> {
    const internals = this.internals;
    return new Promise<void>((resolve, reject) => {
      fs.open(internals.path, internals.mode, (err, fd) => {
        if (err) {
          reject(err);
          return;
        }
        internals.fd = fd;
        resolve();
      });
    });
  }

  override async close(): Promise<void> {
    const internals = this.internals;
    if (internals.fd === undefined) return;
    await super.close();
    internals.fd = undefined;
  }
}
