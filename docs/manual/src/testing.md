# Testing and performance

Everything here runs in a nested session on its own Xvfb, so it works on a
machine without a GPU and never touches the desktop you are using.

## Unit tests and coverage

```sh
cargo test --workspace
cargo llvm-cov --workspace --summary-only   # needs cargo-llvm-cov
```

CI runs the coverage job on every push and keeps `lcov.info` as an artifact.

## Screenshots

`tools/screens.py` opens panels and compares them with the pictures in
`tests/screens/`; `--update` writes new ones.

## Real programs

`tools/clients.py` starts the GTK, Qt, terminal, Firefox and X11 programs
that are installed, waits for each window, takes a screenshot, closes it and
checks the session survived. `--list` shows what it knows. The report and
screenshots go to `target/clients/`.

## Performance

`tools/bench.py` measures

- **idle CPU and memory** of the compositor while nothing happens,
- **frame time** while panels open and close (`nande msg perf`),
- **key-to-screen latency**: `nan-probe` (`tools/bench`) presses a key on its
  own window through the virtual keyboard protocol and reads when the
  repainted frame was presented.

```sh
cargo build -p nande -p nan-bench
tools/bench.py                 # compare with tests/bench/baseline.json
tools/bench.py --runs 3        # best of three, on a busy machine
tools/bench.py --update        # store the result as the new baseline
```

It fails when a number passes the baseline times `--factor` (2 by default,
3 in CI) plus a small margin, so only large regressions turn CI red. The
baseline is machine-specific: refresh it from the CI job's `bench.json`
artifact after a deliberate change.

## Long runs

`tools/soak.py --minutes 1440` keeps a session busy for a day and fails when
its memory keeps growing.
