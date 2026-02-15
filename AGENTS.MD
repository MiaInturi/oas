# AGENTS

## Purpose

This repository is a fork of `readmeio/oas`.
Most fork-specific behavior currently lives in parser bundling normalization:
`packages/parser/src/lib/hoistBundledSchemas/`.

Primary goal: keep fork delta intentional, test-backed, and easy to rebase on upstream.

## Scope Priorities

1. Prefer changes inside `packages/parser/` unless the task clearly requires cross-package edits.
2. In `packages/parser/src/index.ts`, keep `parse`, `dereference`, and `validate` behavior stable unless explicitly requested.
3. For bundling work, treat `hoistBundledSchemas` as orchestration and keep logic in focused helpers under `packages/parser/src/lib/hoistBundledSchemas/helpers/`.

## Design Rules For AI-Generated Code

- Keep functions small and purpose-specific; split large files early.
- Favor deterministic transforms (stable naming, stable traversal order, collision-safe schema naming).
- Preserve non-schema metadata and refs (example: `x-doc-refs` should remain unchanged).
- Rewrite only schema-context refs; do not rewrite doc/content refs.
- Add comments only when the "why" is non-obvious; avoid long tutorial comments in production code.

## Testing Rules (Required)

For each new bundling normalization behavior:

1. Add or update at least one integration fixture in:
   `packages/parser/test/specs/bundling/`.
2. Add or update focused helper unit tests in:
   `packages/parser/test/lib/hoistBundledSchemas/helpers/`.
3. Assert both positive behavior and safety behavior:
   - refs become `#/components/schemas/...` where expected;
   - refs like `#/paths/...` do not leak into final schema refs;
   - non-schema refs/metadata are preserved.

Prefer compact, readable fixtures with consistent naming (for example `Pet`, `Owner`) over noisy domain mixes.

## Validation Commands

Run from repo root:

- Targeted helper tests:
  - `npx vitest packages/parser/test/lib/hoistBundledSchemas --run`
- Targeted bundling tests:
  - `npx vitest packages/parser/test/specs/bundling/bundling.test.ts --run`
- Full suite:
  - `npm test`
- Lint + formatting gate:
  - `npm run lint`

## PR Checklist

- [ ] Fork-specific behavior is isolated and intentional
- [ ] Existing parser APIs are not unintentionally changed
- [ ] Integration + helper tests cover the new logic
- [ ] `packages/parser/README.md` documents only fork-specific behavior
- [ ] `npm test` and `npm run lint` pass
