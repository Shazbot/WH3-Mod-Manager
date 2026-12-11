# S21 compression oracle

These are preserved S20 TypeScript implementations from `feature/rust-backend` at `0948a12d`:
`analyzer.ts`, `compressor.ts`, `policy.ts`, `vanillaGuardrail.ts`, and `stagingCompressor.ts`.
Only imports of the renderer-facing result types and native binding were redirected to the live shared
types/binding. They remain executable as the TS parity oracle after S21 removes production modules.

The legacy staging implementation is retained as source snapshots in `../legacyStaging/*.snapshot`;
its end-to-end executable goldens are the checked-in fixtures exercised by `test/s21`.
