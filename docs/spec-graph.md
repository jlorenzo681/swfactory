# The spec graph

Twelve documents, five rounds of review behind them. The tree is real — `parent` frontmatter — and the dashed edges are the dependency layer, which lives in the architecture's module table rather than in each leaf, so they are drawn from there.

Solid edge = `parent`. Dashed edge = depends-on. Read the [architecture](../architecture.md) for what each module owns; the [`docs/run-pipeline.md`](run-pipeline.md) picture is what those modules do in sequence.

```mermaid
flowchart TD
  classDef goal fill:#12263a,stroke:#3b82f6,color:#e8f1ff
  classDef arch fill:#241a3a,stroke:#8b5cf6,color:#efe8ff
  classDef mod fill:#12302a,stroke:#10b981,color:#e6fff6

  goal["swfactory<br/>goal-and-requirements"]:::goal
  arch["swfactory-architecture<br/>architecture-design"]:::arch

  cli["swfactory-cli"]:::mod
  config["swfactory-config"]:::mod
  queue["swfactory-queue"]:::mod
  worktree["swfactory-worktree"]:::mod
  exec["swfactory-exec"]:::mod
  worker["swfactory-worker"]:::mod
  verify["swfactory-verify"]:::mod
  publish["swfactory-publish"]:::mod
  report["swfactory-report"]:::mod
  plane["swfactory-plane"]:::mod

  goal --> arch
  arch --> cli
  arch --> config
  arch --> queue
  arch --> worktree
  arch --> exec
  arch --> worker
  arch --> verify
  arch --> publish
  arch --> report
  arch --> plane

  cli -. depends-on .-> config
  cli -. depends-on .-> queue
  cli -. depends-on .-> worktree
  cli -. depends-on .-> worker
  cli -. depends-on .-> verify
  cli -. depends-on .-> publish
  cli -. depends-on .-> report
  cli -. depends-on .-> plane
  publish -. depends-on .-> worktree
  worker -. depends-on .-> exec
  verify -. depends-on .-> exec
  plane -. depends-on .-> config
  plane -. depends-on .-> queue
```

Three modules have no upstream edges — `config`, `queue` and `exec` — which is why they are the first thing to build. `publish → worktree` is the only edge from a module that writes to git; `worker → exec` and `verify → exec` both point at the one harness that runs a child process, so a stop costs one kill path instead of two. `plane` is deliberately off the run path, depending only on `config` and `queue`, which is what makes "`run` never talks to the board" a property of the graph rather than a promise. `cli` has wide edges because it is the single place the sequence lives.
