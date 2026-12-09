## API response comparison: v1 → v2

**1 ok, 2 regression(s), 0 failed, 0 new, 0 missing.** Exit status 1: at least one endpoint regressed beyond its thresholds.

| Endpoint | Request | Verdict | Status | Size (median) | Time (median) | Time (p95) | Structure |
| --- | --- | --- | --- | --- | --- | --- | --- |
| health | <code>GET /api/health</code> | ok | 200 | 37 → 37 B (+0.0%) | 0.8 → 0.7 ms (-3.8%) | 0.9 → 0.9 ms (+9.8%) | unchanged |
| order | <code>GET /api/orders/42</code> | **regression** | 200 | 103 → 103 B (+0.0%) | 0.8 → 41.8 ms (+5227.7%) **over limit** | 1.1 → 42.8 ms (+3650.5%) | unchanged |
| users | <code>GET /api/users</code> | **regression** | 200 | 201 → 290 B (+44.3%) **over limit** | 0.7 → 0.8 ms (+5.0%) | 0.9 → 1.0 ms (+21.4%) | 4 added, 1 removed, 1 type change(s) |

### order: regression

- Regression: median time +5227.7% (+41.0 ms) exceeds the +50% and +10 ms limits

### users: regression

- Regression: 1 field path(s) removed
- Regression: 1 field type change(s)
- Regression: median size +44.3% exceeds the +10% limit

| Change | Path | Type |
| --- | --- | --- |
| added | <code>$.next_cursor</code> | null |
| removed | <code>$.users[].active</code> | boolean |
| type changed | <code>$.users[].id</code> | number → string |
| added | <code>$.users[].last_login</code> | null\|string |
| added | <code>$.users[].roles</code> | array |
| added | <code>$.users[].roles[]</code> | string |

- Baseline: v1 (<code>http://127.0.0.1:8701/</code>), 2026-12-09T20:15:30Z, 15 sample(s) + 2 warmup
- Candidate: v2 (<code>http://127.0.0.1:8702/</code>), 2026-12-09T20:15:31Z, 15 sample(s) + 2 warmup

Timing is wall-clock time measured by one client and is noisy; see "Timing limitations" in the README.
