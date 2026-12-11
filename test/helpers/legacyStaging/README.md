# S21 staging oracle

The S20 `workshopModStaging.ts`, progress model, progress event mapping, and Node staging adapter are
preserved as executable modules from `feature/rust-backend` at `0948a12d`. `workshopStagingNative.ts`
is pinned to its Node fallback so the oracle never dispatches the live S6 backend primitives. S21-0
tests run the executable oracle on isolated temporary roots and freeze observable outputs in fixtures.
