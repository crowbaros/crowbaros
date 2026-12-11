# Domain Docs

How the engineering skills should consume this repo's domain documentation when exploring the codebase.

## Before exploring, read these

- **`GLOSSARY.md`** at the repo root, or
- **`GLOSSARY-MAP.md`** at the repo root if it exists: it points at one `GLOSSARY.md` per context. Read each one relevant to the topic.
- **`docs/VISION.md`**: what CrowbarOS does.
- **`docs/architecture.md`**: how it is built, and where a change goes.

If a glossary file doesn't exist, **proceed silently**. Don't flag its absence; don't suggest creating it upfront. The `/domain-modeling` skill (reached via `/grill-with-docs` and `/improve-codebase-architecture`) creates it lazily when terms actually get resolved.

## Decisions

A resolved decision amends `docs/VISION.md` or `docs/architecture.md`, in the pull request that makes the change, with its reasoning in that pull request. This holds wherever a skill says to record an ADR: this repo keeps its decisions in those two files and has no `docs/adr/`.

## File structure

Single-context repo (most repos):

```
/
├── GLOSSARY.md
└── src/
```

Multi-context repo (presence of `GLOSSARY-MAP.md` at the root):

```
/
├── GLOSSARY-MAP.md
└── src/
    ├── ordering/
    │   └── GLOSSARY.md
    └── billing/
        └── GLOSSARY.md
```

## Use the glossary's vocabulary

When your output names a domain concept (in an issue title, a refactor proposal, a hypothesis, a test name), use the term as defined in `GLOSSARY.md`. Don't drift to synonyms the glossary explicitly avoids.

If the concept you need isn't in the glossary yet, that's a signal: either you're inventing language the project doesn't use (reconsider) or there's a real gap (note it for `/domain-modeling`).

## Flag conflicts with the plan of record

If your output contradicts the vision or the architecture guide, surface it explicitly rather than silently overriding:

> _Contradicts the vision (Lever drives the harnesses a person has), but worth reopening because…_
