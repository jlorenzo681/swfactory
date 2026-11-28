# One task's pipeline

What a run does with a single task, and the loop it repeats until the queue is empty. The ordering is a contract, not an implementation detail — [`src/cli/SPEC.md`](../src/cli/SPEC.md) is where it is stated, and where the reasons live.

Three details the picture makes obvious:

- `worktree.remove` is reached from every path. It is a `finally`, which is why no failure leaves a worktree behind.
- Verification passes through the *same* decision node a second time rather than nesting a second fix turn. One fix turn, then park.
- The `no-changes` branch reaches park without touching `verify` at all. That is what stops an agent that answered in prose from opening an empty pull request.

```mermaid
flowchart TD
  classDef cli fill:#12263a,stroke:#3b82f6,color:#e8f1ff
  classDef mod fill:#12302a,stroke:#10b981,color:#e6fff6
  classDef bad fill:#3a1520,stroke:#ef4444,color:#ffe8ec
  classDef good fill:#123a2a,stroke:#22c55e,color:#e8fff0

  L0["lock · sweep stale claims"]:::cli
  L1["publish.preflight · gh checked once"]:::mod
  L2["queue.claimNext<br/>atomic: find + mark running"]:::mod
  L3["worktree.create<br/>factory/id-N from pinned sha"]:::mod
  L4["worker.run<br/>agent in the worktree"]:::mod
  D1{"worktree.hasChanges"}:::cli
  V1["verify.run<br/>exit code only"]:::mod
  D2{"green"}:::cli
  F1["one fix turn<br/>worker.run → verify.run"]:::mod
  P["park<br/>commit wip: → diff → report → fail → remove keepBranch"]:::bad
  C["worktree.commit + publish.push + publish.openPr"]:::mod
  OK["queue.complete · branch + pr URL"]:::good
  R["worktree.remove · always, finally"]:::cli

  L0 --> L1 --> L2 --> L3 --> L4 --> D1
  D1 -- no --> P
  D1 -- yes --> V1 --> D2
  D2 -- yes --> C --> OK --> R
  D2 -- no --> F1 --> D2
  P --> R
  R --> L2
```
