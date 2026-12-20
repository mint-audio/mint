# Engineering and verification

Start with the owning domain and inspect the caller, shared contracts, and existing tests. Preserve behavior at the same boundaries: API authorization, origin, private audio and secrets, and queue/device state. For provider matching, prefer withholding an uncertain match to acquiring a guessed recording.

Validate behavior with the smallest meaningful build or test. For a cross-layer change, build the browser and the affected Rust binaries, then exercise the route or deployment contract. Use disposable databases, Redis and media fixtures; never point mutation tests at someone’s installation. A successful build alone does not establish playback, provider reachability, or safe rollout.

Publication and deployment need explicit authorization. Do not copy real account details, public hosts, credentials, private logs, or library content into fixtures or documentation.
