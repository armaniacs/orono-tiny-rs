SHELL := /bin/sh
.DEFAULT_GOAL := help

.PHONY: help clean

help:
	@printf '%s\n' \
		'orono-tiny developer targets:' \
		'  make clean   Remove Cargo artifacts for orono-tiny and compiled eval binaries' \
		'               (keeps models, eval-local datasets/results, and other crates in Cargo cache).'

clean:
	@echo "==> Cleaning orono-tiny build artifacts"
	@if command -v cargo >/dev/null 2>&1; then \
		target_dir="$$(cargo metadata --no-deps --format-version 1 2>/dev/null \
			| sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"; \
		case "$$target_dir" in \
			"") ;; \
			"$(CURDIR)"|"$(CURDIR)"/*) \
				if [ -d "$$target_dir" ]; then \
					echo "  removing local Cargo target: $$target_dir"; \
					rm -rf "$$target_dir"; \
				fi ;; \
			*) \
				echo "  cleaning orono-tiny artifacts from shared Cargo target: $$target_dir"; \
				cargo clean -p orono-tiny; \
				cargo clean -p orono-tiny --release; ;; \
		esac; \
	fi
	@if [ -d target ]; then rm -rf target; fi
	@if [ -d eval-local ]; then \
		echo "  removing compiled eval binaries under eval-local/"; \
		find eval-local -type f \( -name 'eval_bench*' -o -name 'spike_pipeline' \) -exec rm -f {} +; \
		rm -rf eval-local/release_baseline/bin eval-local/tuning/bin eval-local/perf2/bin; \
	fi
	@echo "  removing Python bytecode caches"
	@find . -path ./.git -prune -o -type d -name '__pycache__' -exec rm -rf {} + 2>/dev/null || true
	@find . -path ./.git -prune -o -type f -name '*.pyc' -exec rm -f {} + 2>/dev/null || true
	@echo "done."
