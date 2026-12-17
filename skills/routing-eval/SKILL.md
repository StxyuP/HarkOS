---
name: routing-eval
description: Use when generating deterministic tool-routing test cases.
version: 1
author: stx
license: MIT
metadata:
  hermes:
    tags:
      - eval
      - routing
      - hark
    related_skills: []
---

# Routing Eval

## When to use

Evaluate which tool an LLM should route to for a spoken utterance, measure top-1 accuracy across tool and flavor breakdowns, and gate changes on a commit. Applies to hark's native tool-router eval (`scripts/routing_eval.py`, `scripts/gen_routing_cases.py`).

## Always-on rules

### Generation
- Generate cases with `scripts/gen_routing_cases.py` using a fixed seed so output is deterministic.
- Every utterance must be unique — dedupe before writing; never ship duplicate cases.
- Cover every action intent across all tools; target ~1000 cases for the dev split.
- Use 5 flavors: plain, short, long, roundabout, weird — plus a small clarify/no_tool set.
- Generated cases surface failures hand-written cases miss; never rely on hand-written cases alone.

### Running eval
- `python scripts/routing_eval.py --mode live --split dev --cases tests/routing/cases_dev1000.jsonl --workers 8 --retries 2 --out tests/routing/results-....json`
- The harness round-robins over every key in the hark key pool (`hark.llm.pool.load_pool_keys` + comma-separated `GEMINI_LIVE_API_KEY(S)`), so with ~10 keys `--workers 8` is safe (100 cases in ~24 s, 0 errors). With a single key cap `--workers` at 2 — 8 workers on one key exhausts quota within seconds (`1011 quota exceeded`).
- Keys fail in two ways and the harness handles both: quota/429/1011 parks the key for a cooldown, while "service account is deleted or disabled" / `1008` / "API key not valid" removes the key for the run. Both retry on the next key.
- Always pass `--retries 2` so transient quota / 429 / 1011 errors back off and retry instead of failing the case.
- Use `--sample N` for quick checks; run the full 1000 for the commit gate.
- `python scripts/test.py --no-deps` must be green before committing eval changes.

### Measurement & reporting
- Report: overall ok %, tool top-1 %, clarify %, seconds, errors.
- Break down by flavor AND by tool, sorted worst-first — that is where real issues show.
- A lower score on generated cases vs hand-written cases is expected; they measure different difficulty distributions.
- `clear` / `no_tool` cases must expect no tool call; a tool call on those is an automatic fail.

## Pitfalls
- `--workers 8` on the live model exhausts quota; cases fail with `1011` and the run produces unusable data. Use 2.
- Treat quota / 429 / 1011 as retryable, not a hard failure — wrap the per-case call in a retry loop with backoff.
- Do not compare generated-case scores to hand-written-case scores directly; different difficulty distributions.

## Commit discipline
- Single baseline commit; clean tree; no leftover debris.
- Archive-before-delete for old case files when rotating splits.
