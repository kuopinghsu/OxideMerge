# Policy check: fail

**Failed: 1 failed, 1 passed**

The files differ. 1 added, 4 modified

| Check | Result | Looked at | Findings |
|---|---|--:|--:|
| No protected file is gone | Passed | 1 | 0 |
| Values within their limits | Failed | 2 | 3 |

## Values within their limits: failed

- `limits.json`:2: `$["speed"]`: is above 120 (`100` → `150`)
- `limits.json`:3: `$["db_password"]`: is above 5 (`***` → `***`)
- `` 設定 `x`|y.json ``:1: `$["speed"]`: changed by more than 60 % (`1` → `90`)

Not evaluated:

- `` 設定 `x`|y.json ``: `$.db_password`: leads to nothing in this file

OxideMerge VERSION, policy SHA-256 `5cf9e7a156d4beb0be49687e34177e9679f080761cb1397549138651ae82adef`
