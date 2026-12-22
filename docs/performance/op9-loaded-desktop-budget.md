# OP9 loaded desktop budget scope

The loaded desktop input budget is calibrated for four KVM vCPUs and two
concurrent publishing clients. The existing p95 ≤ 33 ms and p99 ≤ 50 ms
input-to-frame-ack limits and one-refresh-period compositor-work limit are
unchanged. A one-client run can still provide characterization; it cannot
report this two-client numerical budget as passed.

For each profiling-on and profiling-off boot, the reference rechecks the
primary client's 125 sequential acknowledgements and reconstructs the
peer's 240-frame progress from the raw serial log. It requires peer
publications across early, middle and late measured inputs, completion after
the measured interval, and exact agreement with the saved peer report.
The verifier also replays the raw `run.log` timing records and guest
compositor counters, using the same parser as the collector. The saved
post-warmup samples and exact maximum compositor work must match that
replay. A missing raw log, missing peer or inconsistent report is a
verification failure. Older summary-only results retain their original
scope and are not requalified by this check.

Select the reference workload with
`--scene desktop-loaded --desktop-clients 2 --vcpus 4 --boots 5`.
Request `--desktop-clients 1` for characterization only; the report retains
the measurements but labels the gate unavailable and the run `incomplete`
(exit 2). A pass covers the selected scene, not all of OP9. The two-client
[measurement history](measurements.md#two-publishing-clients) remains as
reported; the host contract tests here do not create new KVM measurements.
