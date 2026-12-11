# heiko-outputs

A run's deliverables in one place (ADR 0084). The agent hands a file over
with the `output` tool; a copy is kept then, in the project's blobs, so it
outlives the run's workspace and is exactly what was handed over. The
run's inspector lists its outputs, the project's **Outputs** page lists
every run's, and **Save to Downloads** writes the copy to `~/Downloads`,
beside a file of the same name (`report (2).md`), never over it.

Handing the same path over again is its next version; the record of each
output lives in the plugin's project store.
