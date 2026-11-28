# The spec graph

Ten documents, four rounds of review. The tree is real — `parent` frontmatter — and the dashed edges are the dependency layer, which lives in the architecture's module table rather than in each leaf, so they are drawn from there.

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
  worker["swfactory-worker"]:::mod
  verify["swfactory-verify"]:::mod
  publish["swfactory-publish"]:::mod
  report["swfactory-report"]:::mod

  goal --> arch
  arch --> cli
  arch --> config
  arch --> queue
  arch --> worktree
  arch --> worker
  arch --> verify
  arch --> publish
  arch --> report

  cli -. depends-on .-> config
  cli -. depends-on .-> queue
  cli -. depends-on .-> worktree
  cli -. depends-on .-> worker
  cli -. depends-on .-> verify
  cli -. depends-on .-> publish
  cli -. depends-on .-> report
  publish -. depends-on .-> worktree
```

Two modules have no upstream edges — `config` and `queue` — which is why they are the first thing to build. `publish → worktree` is the only leaf-to-leaf edge: the git mutex and the branch live in `worktree`, so nothing can be pushed without it. `cli` has wide edges because it is the single place the sequence lives.
