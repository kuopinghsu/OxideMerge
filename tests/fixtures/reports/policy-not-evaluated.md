# Policy check: not\-evaluated

**Failed: 1 failed, 3 not evaluated**

The files differ. 1 added, 4 modified

| Check | Result | Looked at | Findings |
|---|---|--:|--:|
| Everything was compared | Failed | 5 | 1 |
| Values within their limits | Not evaluated | 3 | 0 |
| Changes are reviewed | Not evaluated | 0 | 0 |
| The merge is verified | Not evaluated | 0 | 0 |

## Everything was compared: failed

- `broken.json`: could not be understood (`Side 2: EOF while parsing an object at line 2 column 0; use Text view`)

## Values within their limits: not evaluated

Not evaluated:

- `broken.json`: could not be understood (`EOF while parsing an object at line 2 column 0`)
- `gone/*.json`: no file is called this

## Changes are reviewed: not evaluated

Not evaluated:

- no review was given

## The merge is verified: not evaluated

Not evaluated:

- no merge was given to verify

The names in a review are not verified: whoever has the review file can change its decisions.

OxideMerge VERSION, policy SHA-256 `738fc39ae03ba32797af5dea277d10c4a80c864df7df6e08989406f15e3b17cb`
