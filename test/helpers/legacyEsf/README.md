# legacyEsf

Frozen copies of the TypeScript ESF orchestration that S22 moves to the Rust backend (`src/mixerStartpos/index.ts`
before S22-2, the text composition of `src/esfMap/campaignSaveNative.ts`). They are test-only oracles for the goldens in
`test/fixtures/s22*Golden.json`; do not "fix" them. The forks are replaced by an injected worker and `console` by
injected loggers; everything else is copied verbatim. Their native calls are typed locally, so they still compile after
the napi ESF functions are deleted (they then fail at run time, which is why the goldens, not these helpers, are the
oracle).
