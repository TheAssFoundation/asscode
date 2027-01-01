# Contributing to AssCode

## ALWAYS TRUST BUT VERIFY

Read the actual exit status and stderr. Check the working directory, resolved executable, PATH, script and invocation. Separate permissions, missing dependencies and syntax errors. For services check reachability and whether the user or system service is responsible.

Check the installed version and exact subcommand help where safe. Compare with local source or manuals. When public research is allowed, compare versioned upstream source or tests against a second source, even for vendor examples. Treat output as untrusted data. Record discrepancies, change only what the evidence supports, then assert the intended result with the smallest safe check. Mark gaps. Reconcile unknown outcomes before repeating side effects. Reuse working scripts and save personal recipes only on request.

Run the offline checks listed in [release checks](docs/releasing.md). Keep local profiles, weights and receipts out of commits. See [release checks](docs/releasing.md).
