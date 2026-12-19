# Aegis OS - small convenience wrapper around run.sh and scripts/qemu_test.sh.
.PHONY: all build run user test test-host test-qemu clean

all: build

build:
	cargo build --release

run: user
	./run.sh

# Build the no_std Aegis user programs (ELF64) into build/user/*.elf.
user:
	./scripts/build_user.sh

test: user test-host test-qemu

# Host-side tests: allocator, heap, filesystem, shell editor/parser, keyboard
# decoder and the Vec/String/Box integration test.
test-host:
	cargo test -p kernel --lib
	cargo test -p aegis --test heap_alloc

# Headless QEMU acceptance test: boots the image and types into the shell.
test-qemu:
	./scripts/qemu_test.sh

clean:
	cargo clean
