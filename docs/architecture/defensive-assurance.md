# Defensive assurance programme

DunitOS should be designed and qualified for hostile inputs and unreliable
environments without assuming that applications, peers, peripherals or files
are trustworthy. This is a security engineering goal, not a claim that the
system is free of vulnerabilities. The programme accompanies the
[network-first roadmap](../network/network-first-roadmap.md) and existing
ABI, capability, release and recovery contracts.

## Review model

| Situation | Expected system property | Evidence to collect |
| --- | --- | --- |
| Untrusted native or compatibility application | Authority is limited to the application's explicitly granted resources; ownership is not inferred from metadata | Documented capability contract, source inventory and existing isolation/lifecycle regressions |
| Untrusted network peer or unavailable interface | Protocol parsing, connection state and resource use remain bounded; failures are explicit and unrelated clients keep their documented behavior | Protocol standards conformance, controlled normal peer, timeout/reconnect and sustained-workload results |
| Untrusted document, configuration or package | Declared formats are checked before interpretation; application files do not become system policy | Existing parser/format checks, manifest and content-integrity verification, ordinary invalid-input unit tests |
| Service failure, resource pressure, or peripheral disconnect | Errors and retirement are observable; DMA, storage and object lifetime remain accounted for | Existing lifecycle, normal fault/recovery and bounded-resource qualification logs |
| Interrupted update or unverified artifact | Installed state and recovery contracts remain explicit; unverifiable artifacts are not described as trusted | Reproducible build receipt, dependency inventory, artifact hash and verification status, recovery tests |
| Concurrent operations | Ownership and state-machine transitions are explicit and correctly serialized | Source review, documented serialization and ordinary concurrency regressions |

Use the [2026 CWE Top 25](https://cwe.mitre.org/top25/) as a risk taxonomy, with
special attention to memory bounds and lifetimes, input validation, arithmetic
and concurrency, authorization, resource limits and integrity. Not every CWE
applies to an operating system component. Record the relevant contract, actual
evidence and remaining coverage instead of treating taxonomy membership as
proof that a defect exists.

The [NIST Secure Software Development Framework (SP 800-218 v1.1)](https://csrc.nist.gov/pubs/sp/800/218/final)
provides the release and continuous-improvement framework. Incorporate
reviewable source, pinned inputs where possible, precise build provenance and
a reproducible qualification gate. Secure defaults and independent layers of
defense remain design goals; changes to public permissions, trust roots, boot
or update formats require their own explicit contract.

## Nightly assurance loop

1. Inventory source and currently supported paths; mark unqualified paths as
   such, including architecture and physical hardware differences.
2. Review declared invariants and test coverage. Run existing standard host
   suites and legitimate native functionality/recovery tests in disposable
   local fixtures, recording exact source/ELF/media provenance and outcomes.
3. Prioritize defensive recommendations based on impact, affected contract,
   evidence quality and existing controls. Separate confirmed ordinary
   correctness defects from hypotheses and missing evidence.
4. Implement bounded corrective changes in the normal engineering workflow;
   preserve independent regressions and previous compatibility. Require
   passing qualified CI before publication.
5. Keep detailed assurance findings private until resolved and validated;
   public release notes describe protections and qualification honestly, not
   operational abuse instructions or unsupported security guarantees.

The audit is confined to the project's controlled artifacts and isolated
test environment. Do not equate passing QEMU tests with physical verification,
a comprehensive security audit, or a guarantee of immunity from attack.
