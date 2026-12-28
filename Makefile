# Shortcuts for daily work. Only cargo is called, so the recipes run in cmd, PowerShell and sh alike.
RUN = cargo run -p smooth-shell
V ?= bar

.DEFAULT_GOAL := help
.PHONY: help install build try quit restore test lint fmt check render

help:
	@echo make install - build the release and install it, replacing the running copy
	@echo make try     - run a trial copy beside the taskbar
	@echo make build   - build the release only
	@echo make check   - format check, clippy and tests
	@echo make fmt     - format the code
	@echo make test    - run the tests
	@echo make lint    - run clippy
	@echo make render V=widget-cpu - save a picture of one view to target
	@echo make quit    - close the running copy
	@echo make restore - bring the Windows taskbar back

install:
	$(RUN) --release -- --install

build:
	cargo build --release -p smooth-shell

try: quit
	$(RUN) --profile fast -- --try

quit:
	$(RUN) --profile fast -- --quit

restore:
	$(RUN) --profile fast -- --restore

test:
	cargo test --workspace

lint:
	cargo clippy --workspace --all-targets

fmt:
	cargo fmt --all

check:
	cargo fmt --all -- --check
	cargo clippy --workspace --all-targets
	cargo test --workspace

render:
	$(RUN) --profile fast -- --render $(V) target/$(V).png
