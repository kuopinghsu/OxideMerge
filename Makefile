# OxideMerge build helpers. Requires GNU Make and a Rust toolchain (cargo).
# Run `make help` for the list of targets.

CARGO ?= cargo
BIN   := oxidemerge
ARGS  ?=
# `make release PERF_LOG=1` compiles the performance log in. It is left out otherwise.
ifeq ($(PERF_LOG),1)
export PERF_LOG
APPIMAGE_PERF_ENV := --env PERF_LOG=1
endif

# `cargo pkgid` prints ".../OxideMerge#oxidemerge@0.9.3" (or "...#0.9.3").
# Make before 4.3 (macOS ships 3.81) treats a bare `#` inside a function call as a comment.
HASH    := \#
VERSION := $(lastword $(subst @, ,$(subst $(HASH), ,$(shell $(CARGO) pkgid))))

ifeq ($(OS),Windows_NT)
  # Use Git for Windows Bash even when the WSL launcher comes first on PATH.
  HOST_BASH ?= $(shell git --exec-path)/../../../bin/bash.exe
  EXE      := .exe
  PLATFORM := windows
  # AMD64 or ARM64, named as the CI packages name them; a 32-bit make on 64-bit Windows
  # finds the machine in PROCESSOR_ARCHITEW6432.
  MACHINE  := $(subst AMD64,x64,$(subst ARM64,arm64,$(or $(PROCESSOR_ARCHITEW6432),$(PROCESSOR_ARCHITECTURE))))
  # Where cargo puts its home: the user profile, whatever HOME a Unix-like shell sets.
  USER_HOME := $(or $(USERPROFILE),$(HOME))
else
  HOST_BASH ?= bash
  EXE      :=
  PLATFORM := $(shell uname -s | tr A-Z a-z)
  MACHINE  := $(shell uname -m)
  USER_HOME := $(HOME)
endif

TARGET_DIR  := $(if $(CARGO_TARGET_DIR),$(subst \,/,$(CARGO_TARGET_DIR)),target)
RELEASE_BIN := $(TARGET_DIR)/release/$(BIN)$(EXE)
# The build tuned for size (the `release-size` profile in Cargo.toml), as CI packages it.
SIZE_BIN    := $(TARGET_DIR)/release-size/$(BIN)$(EXE)
# On Windows, `oxidemerge.com` beside the program waits for it on a command line (launcher/).
ifeq ($(OS),Windows_NT)
LAUNCHER    := $(BIN)-launcher
# $(call launcher,PROFILE): builds it into the folder of the program built with that profile.
launcher     = $(CARGO) build --profile $(1) -p $(LAUNCHER)
copy         = powershell -NoProfile -Command "Copy-Item -Force '$(1)' '$(2)'"
endif
DIST_NAME   := $(BIN)-$(VERSION)-$(PLATFORM)-$(MACHINE)
DIST_DIR    := dist/$(DIST_NAME)

.DEFAULT_GOAL := all

.PHONY: all help build release opt-size run run-release demo demo-text demo-3way demo-3way-merge demo-3way-folder demo-conflict \
        demo-web demo-web-text demo-web-headings demo-web-tables \
        test docs-check docs-html docs-links gui-smoke ui-smoke ui-baselines ci-baselines bench bench-quick docker-test check check-platforms lint deny release-check fmt fmt-check ci install uninstall shell-register shell-unregister \
        languages dist appimage user-guide user-guide-pdf update-snapshots clean

# Print through Make so the help text is literal in every shell.
# Keep every help line ≤ 80 columns (only $(VERSION) expands).
define HELP_TEXT
OxideMerge $(VERSION) - make targets
  all               Release build (default, same as release)
  release           Optimized build in target/release/; a later one reuses it
  opt-size          Size-tuned build in target/release-size/, as CI packages
  build             Debug build
                    Add PERF_LOG=1 to include the performance log
  run               Run the debug build, pass arguments with ARGS="left right"
  run-release       Run the release build with ARGS
  demo              Folder compare of samples/left and samples/right
  demo-text         2-way text compare of the sample main.rs files
  demo-3way         3-way text compare of samples/three
  demo-3way-merge   3-way merge of the sample settings files, with conflicts
  demo-3way-folder  3-way folder compare of samples/three/folders
  demo-conflict     Resolve the sample Git conflict file
  demo-web          Web page compare of the sample release notes pages
  demo-web-text     Web page compare of complex text (try the Formatted mode)
  demo-web-headings Web page compare of renamed, moved and re-levelled headings
  demo-web-tables   Web page compare of tables: changed cells, rows and columns
  test              Run the unit, window and command line tests
  docs-check        Document tests only: EN/zh-TW structure, local links,
                    anchors and pictures, versions, JSON examples, options
  docs-html         User guides as HTML pages in target/docs-html to look at;
                    an Asciidoctor warning fails it (needs asciidoctor)
  docs-links        Fetch the other sites the documents link to: by hand,
                    before a release (needs a network and curl)
  gui-smoke         Open real windows for each primary compare mode
                    (needs a display or Xvfb)
  ui-smoke          Same as gui-smoke
  ui-baselines      Capture/compare --ui-test scenario screenshots
                    (UPDATE=1 to write baselines)
  ci-baselines      Same as ui-baselines
  bench             Compare-engine benchmarks (release-size);
                    see docs/benchmarks.md
  bench-quick       Same benches with --release
                    (faster to build, not package timing)
                    Pass LARGE=1|2|3 ONLY=text RUNS=5 WARMUP=1
                    SAVE=path writes a baseline with the machine and run;
                    BASELINE=path only compares
                    Default is 5 measured runs after 1 uncounted warmup
                    (RUNS=3 WARMUP=0 for the old timing)
  docker-test       Check Linux in a Docker container, with real test servers
  check             Type-check all targets
  check-platforms   Type-check for Windows, macOS and Linux
  lint              Clippy with warnings treated as errors
  deny              cargo-deny: licenses, bans, sources and advisories
  fmt / fmt-check   Format the code / verify formatting
  release-check     Before pushing a tag: version, changelog notes and
                    release date
  ci                check + lint + test + deny
                    (+ release-check on the release tag)
  install           cargo install into ~/.cargo/bin
  uninstall         Remove the installed binary
  shell-register    Install, then add the file manager entries
                    (Explorer, Finder, Linux)
  shell-unregister  Remove the file manager entries
  languages         List the available UI languages
  dist              Size-tuned build packaged into dist/<name>-<os>-<arch>
  appimage          Linux AppImage in dist/ for RHEL 8+
                    (in Docker when it answers)
  appimage-native   Linux AppImage built on this Linux host
                    (needs its glibc or newer)
  user-guide        User guide PDF files (English, Traditional Chinese)
                    in dist/
  user-guide-pdf    The latest user guide PDF files in docs/dist, to commit
  update-snapshots  Refresh guide images (and README images/ for English)
                    (macOS, Windows, or Linux; Linux starts Xvfb when needed)
                    Pass ARGS="start text" to refresh selected images
  clean             Remove build output and dist/
endef

# A no-op recipe keeps Make from appending its "Nothing to be done" message.
help:
	@$(info $(HELP_TEXT))cd .

all: release

build:
	$(CARGO) build

release:
	$(CARGO) build --release
ifdef LAUNCHER
	$(call launcher,release)
	@$(call copy,$(TARGET_DIR)/release/$(LAUNCHER).exe,$(TARGET_DIR)/release/$(BIN).com)
endif
	@echo Built $(RELEASE_BIN)

opt-size:
	$(CARGO) build --profile release-size
ifdef LAUNCHER
	$(call launcher,release-size)
	@$(call copy,$(TARGET_DIR)/release-size/$(LAUNCHER).exe,$(TARGET_DIR)/release-size/$(BIN).com)
endif
	@echo Built $(SIZE_BIN)

run:
	$(CARGO) run -- $(ARGS)

run-release:
	$(CARGO) run --release -- $(ARGS)

demo:
	$(CARGO) run -- -r samples/left samples/right

demo-text:
	$(CARGO) run -- samples/left/src/main.rs samples/right/src/main.rs

demo-3way:
	$(CARGO) run -- samples/three/left.txt samples/three/base.txt samples/three/right.txt

demo-3way-merge:
	$(CARGO) run -- samples/three/settings/left.ini samples/three/settings/base.ini samples/three/settings/right.ini

demo-3way-folder:
	$(CARGO) run -- -r samples/three/folders/left samples/three/folders/base samples/three/folders/right

demo-conflict:
	$(CARGO) run -- samples/three/conflict.txt

demo-web:
	$(CARGO) run -- samples/web/left.html samples/web/right.html

demo-web-text demo-web-headings demo-web-tables: demo-web-%:
	$(CARGO) run -- samples/web/formatted/$*/left.html samples/web/formatted/$*/right.html

test:
	$(CARGO) test
	$(CARGO) test -p oxidemerge-launcher

# The tests that read the documents, as the CI Documents job runs them. make test (and so
# make ci) runs them with the others. Nothing is fetched: links to other sites are not checked.
DOC_TESTS := i18n::tests::english_and_chinese_documents_keep_the_same_structure \
             i18n::tests::documents_link_to_files_and_anchors_that_exist \
             i18n::tests::documents_name_the_version_in_cargo_toml \
             i18n::tests::documents_show_json_that_the_program_reads_or_writes \
             i18n::tests::documents_name_the_programs_own_options \
             i18n::tests::user_guides_give_each_option_its_value_and_default \
             i18n::tests::user_guides_name_samples_that_exist \
             i18n::tests::every_sample_is_described \
             i18n::tests::documents_name_menu_paths_as_the_interface_shows_them \
             i18n::tests::user_guides_list_the_programs_shortcuts \
             i18n::tests::user_guides_show_the_pictures_the_screenshot_script_takes \
             i18n::tests::ci_runs_the_document_checks_for_each_kind_of_change \
             i18n::tests::the_feature_register_names_code_and_tests_that_exist \
             i18n::tests::the_feature_register_covers_the_feature_comparison \
             i18n::tests::both_feature_comparisons_give_the_same_ratings \
             i18n::tests::the_formats_pages_list_the_extensions_the_program_reads \
             ui::app::gui_tests::formats::the_samples_of_the_formats_page_open_as_it_says \
             ui::app::gui_tests::formats::each_image_format_is_saved_as_the_formats_page_says \
             ui::app::gui_tests::formats::documents_take_in_what_the_formats_page_says_around_their_text \
             core::job::tests::a_job_without_a_kind_compares_as_the_readme_example_shows
# Run with the built program: the user guides' script for continuous integration, and the samples
# as their page says.
DOC_CLI_TESTS := the_user_guides_ci_script_tells_identical_different_and_failed_apart \
                 samples_compare_as_their_readme_says \
                 samples_of_each_format_show_the_same_change

docs-check:
	$(CARGO) test --locked --bin $(BIN) -- --exact $(DOC_TESTS)
	$(CARGO) test --locked --test cli -- --exact $(DOC_CLI_TESTS)

# The guides as HTML pages, with their pictures, to look at before a release.
docs-html:
	"$(HOST_BASH)" scripts/docs-html.sh

# The links to other sites, which docs-check does not fetch; only a missing page fails it.
docs-links:
	"$(HOST_BASH)" scripts/check-links.sh

gui-smoke: release
	"$(HOST_BASH)" scripts/gui-smoke.sh "$(RELEASE_BIN)"

ui-smoke: gui-smoke

# Per-platform UI screenshot baselines for --ui-test scenarios. UPDATE=1 writes/replaces PNGs.
ui-baselines: release
	"$(HOST_BASH)" scripts/ui-test-baselines.sh "$(RELEASE_BIN)" $(if $(UPDATE),--update,) $(ARGS)

ci-baselines: ui-baselines

# Engine benchmarks; host metadata + results under target/bench/. See docs/benchmarks.md.
BENCH_ARGS = $(if $(LARGE),--large "$(LARGE)") \
             $(if $(ONLY),--only "$(ONLY)") \
             $(if $(RUNS),--runs "$(RUNS)") \
             $(if $(WARMUP),--warmup "$(WARMUP)") \
             $(if $(SAVE),--save "$(SAVE)") \
             $(if $(BASELINE),--baseline "$(BASELINE)")

ifeq ($(OS),Windows_NT)
# Resolve Perl before Git Bash adds its own Perl to PATH. The vendored OpenSSL build
# for MSVC needs the native Perl installation (for example, Strawberry Perl).
bench bench-quick: export OPENSSL_SRC_PERL ?= $(or $(PERL),$(subst \,/,$(shell powershell -NoProfile -Command "Get-Command perl.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty Source")),perl)
endif

bench bench-quick:
	"$(HOST_BASH)" scripts/bench-baseline.sh $(if $(filter bench-quick,$@),--quick) $(BENCH_ARGS)

docker-test:
	"$(HOST_BASH)" scripts/docker-test.sh

check:
	$(CARGO) check --all-targets

PLATFORM_TARGETS := x86_64-pc-windows-msvc x86_64-apple-darwin x86_64-unknown-linux-gnu

# Needs the standard libraries: rustup target add $(PLATFORM_TARGETS)
check-platforms:
	$(foreach t,$(PLATFORM_TARGETS),$(CARGO) check --target $(t) &&) echo All platforms OK

lint:
	$(CARGO) clippy --all-targets -- -D warnings
	$(CARGO) clippy -p oxidemerge-launcher --all-targets -- -D warnings

# The CI Dependencies job. Advisories are published without a commit here, so check, lint
# and test do not see them. cargo-deny reads yanked versions from Cargo's copy of the
# crates.io index and never refreshes it, so a version yanked since that copy was made passes
# here and fails in CI: the dry-run update refreshes it, and changes nothing.
deny:
	$(CARGO) update --workspace --dry-run --quiet
	$(CARGO) deny check

fmt:
	$(CARGO) fmt --all

fmt-check:
	$(CARGO) fmt --all --check

# What CI checks before it packages a tag: the tag names the version in Cargo.toml, and
# CHANGELOG.md has notes and a release date for it. Run it before you push the tag; make ci
# runs it too once HEAD carries the tag of this version. (An older tag on HEAD is the last
# release, before the version bump is committed.)
# cmd.exe has no /dev/null: `2>/dev/null` makes it look for that path and print
# "The system cannot find the path specified." It also has no head.
ifeq ($(OS),Windows_NT)
RELEASE_TAG := $(firstword $(shell git tag --points-at HEAD --list "v*" 2>NUL))
VERSION_TAG := $(shell git tag --points-at HEAD --list "v$(VERSION)" 2>NUL)
else
RELEASE_TAG := $(shell git tag --points-at HEAD --list 'v*' 2>/dev/null | head -n 1)
VERSION_TAG := $(shell git tag --points-at HEAD --list 'v$(VERSION)' 2>/dev/null)
endif

release-check:
	"$(HOST_BASH)" scripts/check-version.sh "$(VERSION)" "$(RELEASE_TAG)"

ci: check lint test deny $(if $(VERSION_TAG),release-check)

# Where `cargo install` puts programs.
INSTALL_DIR := $(subst \,/,$(or $(CARGO_INSTALL_ROOT),$(CARGO_HOME),$(USER_HOME)/.cargo))/bin

install:
	$(CARGO) install --path . --locked
ifdef LAUNCHER
	$(call launcher,release)
	@$(call copy,$(TARGET_DIR)/release/$(LAUNCHER).exe,$(INSTALL_DIR)/$(BIN).com)
endif

uninstall:
	$(CARGO) uninstall $(BIN)
ifdef LAUNCHER
	@powershell -NoProfile -Command "Remove-Item -ErrorAction SilentlyContinue '$(INSTALL_DIR)/$(BIN).com'"
endif

# The context menu points at the binary that registers it, so use the installed one, whatever
# is first on the PATH.
INSTALLED := $(INSTALL_DIR)/$(BIN)$(EXE)

shell-register: install
	"$(INSTALLED)" --register-shell

shell-unregister:
	"$(INSTALLED)" --unregister-shell

languages: build
	$(CARGO) run -- --list-languages

dist: opt-size
ifeq ($(OS),Windows_NT)
	powershell -NoProfile -Command "Remove-Item -Recurse -Force -ErrorAction SilentlyContinue '$(DIST_DIR)'; New-Item -ItemType Directory -Force -Path '$(DIST_DIR)' | Out-Null; Copy-Item -Force '$(SIZE_BIN)', '$(TARGET_DIR)/release-size/$(BIN).com', 'LICENSE' '$(DIST_DIR)'; Copy-Item -Recurse 'assets/themes' '$(DIST_DIR)/themes'; Remove-Item -Force -ErrorAction SilentlyContinue '$(DIST_DIR).zip'; Add-Type -AssemblyName System.IO.Compression.FileSystem; [IO.Compression.ZipFile]::CreateFromDirectory('$(DIST_DIR)', '$(DIST_DIR).zip')"
	@echo Created $(DIST_DIR).zip
else
	rm -rf $(DIST_DIR)
	mkdir -p $(DIST_DIR)
	cp $(SIZE_BIN) LICENSE $(DIST_DIR)/
	cp -R assets/themes $(DIST_DIR)/themes
	tar -C dist -czf $(DIST_DIR).tar.gz $(DIST_NAME)
	@echo Created $(DIST_DIR).tar.gz
endif

# The AppImage is built in an AlmaLinux 8 container (glibc 2.28, as CI builds it), so it runs on
# RHEL 8 and newer. A native Linux build links to the host's glibc: one from Ubuntu 22.04 or a
# newer WSL distribution fails on RHEL 8 with "GLIBC_2.xx not found". On Linux, Docker is used
# when its daemon answers as `make appimage` runs (APPIMAGE_DOCKER=auto); APPIMAGE_DOCKER=0 (or
# `make appimage-native`) builds on the host, and APPIMAGE_DOCKER=1 always in Docker.
ifneq ($(filter windows darwin,$(PLATFORM)),)
APPIMAGE_DOCKER := 1
else ifeq ($(PLATFORM),linux)
APPIMAGE_DOCKER ?= auto
# Files the root user in the container writes to dist/ are given back to the host user.
APPIMAGE_OWNER := --env "HOST_UID=$(shell id -u)" --env "HOST_GID=$(shell id -g)"
endif

ifeq ($(PLATFORM),linux)
.PHONY: appimage-native
appimage-native: opt-size
	VERSION='$(VERSION)' "$(HOST_BASH)" scripts/package-appimage.sh
endif

ifneq ($(filter 1 auto,$(APPIMAGE_DOCKER)),)
APPIMAGE_IMAGE := oxidemerge-appimage

.PHONY: appimage-image appimage-docker
appimage-image:
	docker build -t $(APPIMAGE_IMAGE) -f docker/appimage.Dockerfile docker

appimage-docker: appimage-image
	docker run --rm --init --mount "type=bind,source=$(CURDIR),target=/work" --mount "type=volume,source=oxidemerge-appimage-target-$(MACHINE),target=/target" --mount "type=volume,source=oxidemerge-appimage-registry,target=/root/.cargo/registry" --workdir /work --env "VERSION=$(VERSION)" --env CARGO_BUILD_JOBS $(APPIMAGE_PERF_ENV) $(APPIMAGE_OWNER) $(APPIMAGE_IMAGE)
endif

ifeq ($(APPIMAGE_DOCKER),1)
appimage: appimage-docker
else ifeq ($(APPIMAGE_DOCKER),auto)
# A `docker` command whose daemon does not answer (stopped, or a user not allowed to use it)
# builds on the host, as without Docker, saying so.
appimage:
	@if docker info >/dev/null 2>&1; then \
		$(MAKE) --no-print-directory appimage-docker; \
	else \
		if command -v docker >/dev/null 2>&1; then \
			echo "Docker does not answer (is it running, and may this user use it?), so the AppImage is built on this host and needs its glibc or newer." >&2; \
		fi; \
		$(MAKE) --no-print-directory appimage-native; \
	fi
else ifeq ($(PLATFORM),linux)
appimage: appimage-native
else
appimage:
	@echo AppImage packages are built on Linux x86_64 or aarch64 >&2
	@exit 1
endif

# Same PDF files as the CI user-guide job; scripts/build-user-guide.sh lists what it needs.
# Windows and macOS have neither its tools nor its fonts as Linux packages them, so there the
# script runs in a Docker container that does; on Linux it runs as it is.
ifneq ($(filter windows darwin,$(PLATFORM)),)
GUIDE_IMAGE := oxidemerge-user-guide
GUIDE_DOCKER := docker run --rm --mount "type=bind,source=$(CURDIR),target=/work" --workdir /work --env "VERSION=$(VERSION)"

.PHONY: user-guide-image
user-guide-image:
	docker build -t $(GUIDE_IMAGE) -f docker/user-guide.Dockerfile docker

user-guide: user-guide-image
	$(GUIDE_DOCKER) $(GUIDE_IMAGE) bash scripts/build-user-guide.sh dist

user-guide-pdf: user-guide-image
	$(GUIDE_DOCKER) --env UNVERSIONED=1 $(GUIDE_IMAGE) bash scripts/build-user-guide.sh docs/dist
else
user-guide:
	VERSION='$(VERSION)' "$(HOST_BASH)" scripts/build-user-guide.sh dist

# The guides kept in the repository, under names that stay the same from one version to the next.
user-guide-pdf:
	UNVERSIONED=1 VERSION='$(VERSION)' "$(HOST_BASH)" scripts/build-user-guide.sh docs/dist
endif

update-snapshots: release
	"$(HOST_BASH)" scripts/doc-screenshots.sh "$(RELEASE_BIN)" $(ARGS)

# Remove-Item stops inside a path longer than MAX_PATH. Benchmark trees under
# target/bench-data.noindex nest about 60 folders. cmd rmdir rewrites \\?\ into 8.3
# names that are not there, so Windows uses robocopy. See scripts/clean-windows.ps1.
clean:
ifeq ($(OS),Windows_NT)
	powershell -NoProfile -ExecutionPolicy Bypass -File scripts/clean-windows.ps1 "$(TARGET_DIR)" dist
else
	rm -rf '$(TARGET_DIR)' dist
endif
