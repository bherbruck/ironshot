# Search the authoring API

The CLI includes an offline index of Rust declarations, render controls, example calls and guides. Use it in a terminal, from a SolidCraft build script or in an editor integration. A source checkout is only needed to run the examples or open the referenced files.

```sh
ironshot catalog Camera::fit
ironshot catalog geometry cuboid --limit 3
ironshot catalog --json PunctualLight
ironshot catalog --json --limit 5 lighting
ironshot catalog --json > index.json
```

Words match without regard to case. All words must match within a result. Exact symbol names rank above prefixes, descriptions and signatures. For a CLI flag beginning with a dash use `ironshot catalog -- --lighting-passes`.

Text output shows seven matches by default. JSON search shows twelve. Omit the search terms with `--json` to print the complete catalog. Each response has `query`, `total` before limiting and an `entries` array. A search without matches returns an empty array. Limits must be positive.

Entries have a name, kind, source and summary. Types may list members or alternate public paths. Functions and methods include signatures. Example references include one-based source lines and code snippets matching the identifier. They are lexical matches, so confirm the receiver type when several methods share a name.

The [indexer](../build.rs) reads Rust declarations with syn at build time. Public re-exports can shorten names such as `ironshot::Camera`. The index covers optional backends even in builds without an adapter. Check Cargo features, target platform and device support before choosing a backend. It omits macro expansions, trait implementations and private items. Use `cargo doc --no-deps --all-features` for full Rust type documentation.
