# ADR-0010: Public contract tests and reusable conformance suites

- Status: Accepted (maintainer-agreed design; implementation follows the migration plan)
- Date: 2026-12-31
- Related issues or PRs: #200 (architecture migration), #201 / #202 (engineering instructions), #203 (testing decision)

## Context

The migration establishes public, responsibility-oriented crate boundaries in a single Cargo workspace. A Rust trait or function signature constrains types but does not establish all behavioural guarantees. Consumers need confidence in these guarantees without relying on implementation details. Agents working on a narrowly scoped ticket also need a small, discoverable source of executable context.

We need both boundary tests for a crate's public API and reusable conformance tests for independently implemented shared interfaces. Neither replaces unit tests, regression tests or verification of the assembled application.

## Decision

### Test runner and layout

- Use Rust's native test harness and [Cargo integration tests](https://doc.rust-lang.org/book/ch11-03-test-organization.html). No additional general-purpose contract-testing framework is required.
- Each crate owns its public contract and tests. Specify inputs, outputs, errors, invariants, bounds, compatibility and side effects in its design ticket and public documentation before introducing or splitting the crate. Test observable behaviour through its public API.
- Normally use `tests/contracts.rs` (or `tests/contracts/main.rs` for a larger suite), runnable as `cargo test -p <package> --test contracts` once the workspace exists. Document equivalent layouts rather than duplicating tests. Link the public contract, tests and relevant ADRs from the crate's README or scoped instructions.
- Use the existing native async test support and small, deterministic, isolated fixtures as appropriate. Do not expose test-only public hooks, bypass production validation or require live services.

### Reusable conformance and ownership

The owner of a shared interface owns its behavioural contract and reusable conformance suite. Individual implementations own their fixtures/wiring and implementation-specific behaviour tests, and apply the common assertions to their actual public implementations. Contract changes require design approval, updated conformance tests and consumer verification.

Prefer ordinary Rust functions and small generic helpers over a new framework or elaborate macros. Where multiple independent crates need the same behavioural suite, expose it in a responsibility-specific testkit library (for example, `mcp-tool-contract-testkit`); do not create a catch-all test utilities crate or a testkit for every interface without a real reuse need.

Example dependency direction (arrows point from dependent to dependency; names describe the proposed architecture, not existing crates):

```text
endpoint-crate -------------> mcp-tool-contract
      |
      +-- (dev-dependency) -> mcp-tool-contract-testkit
                                       |
                                       +--> mcp-tool-contract
```

- The testkit depends on the public contract, not the endpoint implementations or application. Implementation tests supply instances/fixtures through public interfaces. Only test targets use the testkit, with a dev-dependency in consuming production packages; no production dependency on it.
- The contract crate must not depend on its own testkit, even for tests, to avoid a circular dependency. Test the contract itself with local public-API integration tests and synthetic implementations. A testkit may have unit/integration tests of its own using synthetic implementations to demonstrate that a violated guarantee is detected.
- Prefer independently named cases with useful failure messages identifying the violated guarantee and implementation. Shared assertions must not bake in a particular implementation's private representation or duplicate business logic.
- Consumers verify their own assumptions; application-level integration tests verify composition, including coverage of every registered MCP tool by the relevant checks. Check actual discovery, schemas, annotations, argument decoding, results/errors and conditional write-tool availability; exercise endpoint-specific semantics separately. Account for configuration-dependent registrations. A passing conformance suite alone is not proof of application compatibility.

The first MCP tool contract design must specify what the shared contract guarantees, what is endpoint-specific, how cases are applied to each implementation and how coverage of the actual registry is checked. The exact trait shape, testkit API, and coverage mechanism are reserved for that design/implementation work.

### The MCP tool testkit

[`mcp-tool-contract-testkit`](../../crates/mcp-tool-contract-testkit/README.md) is that library for the MCP tool contract, added (#237) when a second crate needed the same checks. It returns failures instead of panicking. Its registry coverage compares discovery with the calls that succeeded on one connection, so a consumer calls every tool it lists on the connection it checks. The contract's own suite keeps its local helpers.

### Execution

When the Cargo workspace is introduced, update the existing shared check script and CI as needed so they run all intended members and contract/conformance suites with locked dependencies. Preserve current formatting, lint, build, unit, regression and end-to-end guarantees. The same checks must be runnable locally; externally dependent verification remains explicitly opt-in. This ADR records the policy, not the creation of crates, test libraries or new CI jobs.

## Alternatives considered

- **[Pact](https://docs.pact.io/implementation_guides/rust/pact_consumer):** useful for independently deployed service/message consumers and providers. Generating and verifying separate interaction artefacts would add complexity for in-process Rust interfaces in this workspace. Reconsider if independently deployed consumers require it.
- **[tested_trait](https://docs.rs/tested-trait/latest/tested_trait/):** directly associates behavioural tests with trait definitions and instantiates them for implementations. This is a good conceptual fit, but we prefer explicit external test suites, ordinary Rust and no niche procedural macro in the contract itself.
- **[rstest](https://docs.rs/rstest/latest/rstest/):** useful for named parameterised examples and fixtures. Consider a dev-dependency if repetition warrants it; it is not a required contract framework.
- **[proptest](https://proptest-rs.github.io/proptest/):** useful for generated invariants (e.g. serialization round trips, domain bounds) complementing deterministic examples. Consider with reproducible failures if a concrete need is identified.
- **[trybuild](https://docs.rs/trybuild/latest/trybuild/):** useful for particular compile-pass/fail expectations. Consider only where the compile-time behaviour matters and ordinary Rust type checking or documentation tests are insufficient.

All new testing dependencies need a demonstrated need and maintainer approval. No dependency additions are authorised by this ADR.

## Consequences

- A crate's documentation and executable contract give consumers and agents a stable, focused context; a shared behavioural rule has a single responsible owner and can be checked across independent implementations.
- Integration tests cannot depend on private implementation details. Production and test-only dependencies stay separate.
- Conformance suites require maintainers to select meaningful common guarantees, keep fixtures independent and ensure each implementation actually exercises them. A passing suite does not imply exhaustive behavioural proof. App-level coverage and existing regressions remain important.
- Shared testkits add a small maintenance responsibility and another workspace member when justified. Prefer local helpers until genuine reuse exists. Avoid coupling unrelated contracts together and avoid unnecessary extra test runtimes or build overhead.

## Verification and revisit criteria

- For the first crate boundary, verify named contract cases through its public API using positive, boundary and error examples. For the first reusable suite, show it accepts a conforming implementation and detects an intentionally nonconforming synthetic implementation, with no production test hooks.
- For each implementation, prove the conformance cases are actually executed, and at assembly verify coverage of the real registered tools (including configuration-dependent registrations). Preserve MCP end-to-end compatibility and existing regression checks.
- Verify the dependency direction and workspace-wide execution, including the testkit's own tests where present. Document the commands and any equivalent test layout.
- Reconsider the tooling if fixtures/case reuse becomes cumbersome, property/compile-time verification is demonstrably missing, test execution is impractical, or integration boundaries become independently deployed. Record the specific unmet need and compare alternatives before introducing new dependencies.
