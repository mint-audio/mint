#!/usr/bin/env bash
# Mint server bootstrapper.
#
# Copy this one file to a server and run it. It installs the minimum needed to
# build the `mint` launcher (git, Rust, a C compiler), clones the repository
# into $MINT_HOME/src, builds the launcher into $MINT_HOME/bin/mint and runs it.
# The launcher handles everything else: dependencies, builds, services,
# updates, and the boot service. See `./run-local.sh help`.
#
#   ./run-local.sh                 # first run: setup wizard (TUI); later: dashboard
#   ./run-local.sh start|stop|status|logs|update|doctor|service install ...
#
# Options (before the command): --home DIR (default ~/mint-server), -y/--install-deps
# Environment: MINT_HOME, MINT_CHANNEL (develop|dev|main|release, default develop), MINT_REPO,
#              (another repository may be private: then it uses the login of the GitHub CLI, `gh`;
#              both are saved to mint.toml when the home is first created),
#              MINT_STEM_ADDRESS (a Stem server to sign in with, see docs/stem.md; empty: don't ask about one),
#              MINT_LAUNCHER_SRC (build the launcher from this directory),
#              MINT_CARGO_TARGET_DIR (reuse a cargo target dir)
set -euo pipefail

MINT_HOME="${MINT_HOME:-$HOME/mint-server}"
MINT_REPO="${MINT_REPO:-mint-audio/mint}"
MINT_CHANNEL="${MINT_CHANNEL:-develop}"
export MINT_REPO MINT_CHANNEL
ASSUME_YES=0

say() { printf '\033[1;32m==>\033[0m %s\n' "$*" >&2; }
warn() { printf '\033[1;33mwarning:\033[0m %s\n' "$*" >&2; }
die() {
  printf '\033[1;31merror:\033[0m %s\n' "$*" >&2
  exit 1
}
have() { command -v "$1" >/dev/null 2>&1; }

args=()
while (($#)); do
  case "$1" in
    --home)
      [[ $# -ge 2 ]] || die "--home needs a directory"
      MINT_HOME="$2"
      shift 2
      ;;
    --home=*)
      MINT_HOME="${1#--home=}"
      shift
      ;;
    -y | --yes | --install-deps)
      ASSUME_YES=1
      shift
      ;;
    *)
      args+=("$1")
      shift
      ;;
  esac
done

# The launcher tracks its services through Linux /proc; stop before creating or installing anything.
os_name="$(uname -s)"
[[ "$os_name" == Linux ]] || die "Mint's launcher runs on Linux only (it tracks its services through /proc); this system is $os_name. Use a Linux host or VM."
boot_id=""
{ read -r boot_id </proc/sys/kernel/random/boot_id; } 2>/dev/null || true
if [[ ! -r /proc/self/stat || -z "$boot_id" ]]; then
  die "Mint's launcher runs on Linux only and needs a readable /proc (cannot read /proc/self/stat or the kernel boot id)"
fi

mkdir -p "$MINT_HOME"
MINT_HOME="$(cd "$MINT_HOME" && pwd)"
export MINT_HOME
[[ -d "$HOME/.cargo/bin" ]] && PATH="$HOME/.cargo/bin:$PATH"

case "$MINT_CHANNEL" in
  dev) branch=dev ;;
  develop) branch=develop ;;
  main | release) branch=main ;;
  *) die "MINT_CHANNEL must be dev, develop, main or release" ;;
esac

as_root() {
  if [[ $(id -u) -eq 0 ]]; then
    "$@"
  elif have sudo; then
    sudo -- "$@"
  else
    die "need root to run: $1 (install sudo or run as root)"
  fi
}

confirm() {
  ((ASSUME_YES)) && return 0
  [[ -t 0 ]] || return 1
  local reply
  read -r -p "$1 [Y/n] " reply
  [[ -z "$reply" || "$reply" =~ ^[Yy] ]]
}

# Install steps are fixed functions run with argument arrays; nothing is evaluated as shell text.
# Downloads are staged in a private directory inside $MINT_HOME and removed afterwards.
stage=""
cleanup_stage() {
  if [[ -n "$stage" && -d "$stage" ]]; then rm -rf -- "$stage"; fi
  stage=""
}
trap cleanup_stage EXIT
fetch() { curl --proto '=https' --tlsv1.2 -fsSL -o "$2" -- "$1"; }

# Steps run in a `||` context where `set -e` is off, so every command is chained explicitly.
step_apt_packages() { as_root apt-get update && as_root apt-get install -y "${apt_pkgs[@]}"; }
step_dnf_packages() { as_root dnf install -y "${dnf_pkgs[@]}"; }
step_pacman_packages() { as_root pacman -S --needed --noconfirm "${pacman_pkgs[@]}"; }
step_rustup() {
  local triple expected="" actual=""
  case "$(uname -m)" in
    x86_64) triple=x86_64-unknown-linux-gnu ;;
    aarch64 | arm64) triple=aarch64-unknown-linux-gnu ;;
    *)
      warn "no rustup-init for $(uname -m); install Rust from https://rustup.rs"
      return 1
      ;;
  esac
  fetch "https://static.rust-lang.org/rustup/dist/$triple/rustup-init.sha256" "$stage/rustup-init.sha256" &&
    fetch "https://static.rust-lang.org/rustup/dist/$triple/rustup-init" "$stage/rustup-init" || return 1
  read -r expected _ <"$stage/rustup-init.sha256" || true
  actual="$(sha256sum -- "$stage/rustup-init")" || return 1
  actual="${actual%% *}"
  if [[ ! "$expected" =~ ^[0-9a-f]{64}$ || "$actual" != "$expected" ]]; then
    warn "rustup-init SHA-256 checksum mismatch"
    return 1
  fi
  chmod 0700 -- "$stage/rustup-init" && "$stage/rustup-init" -y --profile minimal
}

describe_step() {
  case "$1" in
    step_apt_packages) printf 'sudo apt-get update && sudo apt-get install -y %s' "${apt_pkgs[*]}" ;;
    step_dnf_packages) printf 'sudo dnf install -y %s' "${dnf_pkgs[*]}" ;;
    step_pacman_packages) printf 'sudo pacman -S --needed --noconfirm %s' "${pacman_pkgs[*]}" ;;
    step_rustup) printf 'install Rust: rustup-init from static.rust-lang.org (SHA-256 checked) -y --profile minimal' ;;
  esac
}

# --- prerequisites: git, curl, cc, cargo -----------------------------------------
missing=()
have git || missing+=(git)
have curl || missing+=(curl)
have cc || have gcc || have clang || missing+=(cc)
have cargo || missing+=(rust)

steps=()
apt_pkgs=()
dnf_pkgs=()
pacman_pkgs=()
if ((${#missing[@]})); then
  os_id=""
  os_like=""
  if [[ -r /etc/os-release ]]; then
    # shellcheck source=/dev/null
    os_id="$(. /etc/os-release && echo "${ID:-}")"
    # shellcheck source=/dev/null
    os_like="$(. /etc/os-release && echo "${ID_LIKE:-}")"
  fi
  case " $os_id $os_like " in
    *" debian "* | *" ubuntu "*)
      apt_pkgs=(curl ca-certificates)
      for m in "${missing[@]}"; do
        case "$m" in
          git) apt_pkgs+=(git) ;;
          cc) apt_pkgs+=(build-essential pkg-config) ;;
        esac
      done
      [[ " ${missing[*]} " == " rust " ]] || steps+=(step_apt_packages)
      ;;
    *" fedora "* | *" rhel "* | *" centos "*)
      for m in "${missing[@]}"; do
        case "$m" in
          git) dnf_pkgs+=(git) ;;
          curl) dnf_pkgs+=(curl) ;;
          cc) dnf_pkgs+=(gcc gcc-c++ make pkgconf-pkg-config) ;;
        esac
      done
      ((${#dnf_pkgs[@]})) && steps+=(step_dnf_packages)
      ;;
    *" arch "*)
      for m in "${missing[@]}"; do
        case "$m" in
          git) pacman_pkgs+=(git) ;;
          curl) pacman_pkgs+=(curl) ;;
          cc) pacman_pkgs+=(base-devel) ;;
        esac
      done
      ((${#pacman_pkgs[@]})) && steps+=(step_pacman_packages)
      ;;
    *) warn "unknown Linux distribution; install manually: ${missing[*]}" ;;
  esac
  [[ " ${missing[*]} " == *" rust "* ]] && steps+=(step_rustup)

  say "Missing prerequisites: ${missing[*]}"
  if ((${#steps[@]})); then
    for s in "${steps[@]}"; do printf '  %s\n' "$(describe_step "$s")" >&2; done
    if confirm "Run these steps now?"; then
      if [[ " ${steps[*]} " != " step_rustup " ]]; then
        [[ $(id -u) -eq 0 ]] || have sudo || die "sudo is required to install packages"
      fi
      stage="$(mktemp -d "$MINT_HOME/.bootstrap-XXXXXX")"
      for s in "${steps[@]}"; do
        say "$(describe_step "$s")"
        "$s" || die "install step failed: $(describe_step "$s")"
      done
      cleanup_stage
      [[ -d "$HOME/.cargo/bin" ]] && PATH="$HOME/.cargo/bin:$PATH"
    else
      die "install the prerequisites above (or re-run with -y), then run this script again"
    fi
  fi
  for t in git cargo; do have "$t" || die "$t is still missing"; done
  have cc || have gcc || have clang || die "a C compiler (cc) is still missing"
fi

# --- repository access -------------------------------------------------------------
# Mint is public and read without any login. A private copy needs the GitHub CLI and its login.
git_open() { GIT_TERMINAL_PROMPT=0 GCM_INTERACTIVE=never git -c credential.helper= -c credential.https://github.com.helper= "$@"; }

# The helper text is constant; the gh path is passed as an opaque environment value.
git_gh() {
  local gh_bin
  gh_bin="$(command -v gh)"
  # shellcheck disable=SC2016 # git's helper shell expands $MINT_GH_BIN, not this one
  env -u GH_TOKEN -u GITHUB_TOKEN GIT_TERMINAL_PROMPT=0 MINT_GH_BIN="$gh_bin" git -c credential.helper= \
    -c credential.https://github.com.helper= \
    -c 'credential.https://github.com.helper=!"$MINT_GH_BIN" auth git-credential' "$@"
}

download() {
  local url="https://github.com/$MINT_REPO.git" err
  if err="$(git_open ls-remote "$url" HEAD 2>&1 >/dev/null)"; then
    git_open clone --branch "$branch" "$url" "$MINT_HOME/src"
    return
  fi
  [[ "$err" == *"could not read Username"* || "$err" == *"Authentication failed"* || "$err" == *"not found"* ]] || die "could not reach $url: $err"
  have gh || die "$MINT_REPO is private or doesn't exist. For a private copy, install the GitHub CLI (https://cli.github.com), run 'gh auth login' and try again"
  if ! env -u GH_TOKEN -u GITHUB_TOKEN GH_PROMPT_DISABLED=1 gh auth status --hostname github.com >/dev/null 2>&1; then
    [[ -t 0 ]] || die "$MINT_REPO needs a login; run: gh auth login --hostname github.com --git-protocol https --web"
    say "Log in to GitHub, because $MINT_REPO is private"
    env -u GH_TOKEN -u GITHUB_TOKEN gh auth login --hostname github.com --git-protocol https --web
  fi
  git_gh clone --branch "$branch" "$url" "$MINT_HOME/src"
}

# --- launcher source ---------------------------------------------------------------
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [[ -f "$script_dir/services/mint-launcher/Cargo.toml" && -z "${MINT_LAUNCHER_SRC:-}" ]]; then
  # Running from a checkout: build the launcher from it (the launcher clones src/ itself).
  launcher_src="$script_dir/services/mint-launcher"
else
  if [[ ! -d "$MINT_HOME/src/.git" ]]; then
    say "Cloning $MINT_REPO ($branch) into $MINT_HOME/src"
    download
  fi
  launcher_src="${MINT_LAUNCHER_SRC:-$MINT_HOME/src/services/mint-launcher}"
fi
launcher="$MINT_HOME/bin/mint"
if [[ ! -f "$launcher_src/Cargo.toml" ]]; then
  [[ -x "$launcher" ]] || die "launcher source not found at $launcher_src (does the $branch branch include services/mint-launcher?)"
  launcher_src=""
fi

# --- build + install the launcher -------------------------------------------------
needs_build=1
if [[ -z "$launcher_src" ]]; then
  needs_build=0
elif [[ -x "$launcher" ]] && [[ -z "$(find "$launcher_src/src" "$launcher_src/Cargo.toml" "$launcher_src/Cargo.lock" -newer "$launcher" -print -quit 2>/dev/null)" ]]; then
  needs_build=0
fi
if ((needs_build)); then
  target="${MINT_CARGO_TARGET_DIR:-$MINT_HOME/build/target}"
  mkdir -p "$MINT_HOME/bin" "$MINT_HOME/logs" "$target"
  say "Building the mint launcher (first time takes a minute or two)"
  if ! CARGO_TARGET_DIR="$target" cargo build --release --locked --manifest-path "$launcher_src/Cargo.toml" >"$MINT_HOME/logs/launcher-build.log" 2>&1; then
    tail -n 40 "$MINT_HOME/logs/launcher-build.log" >&2
    die "launcher build failed (full log: $MINT_HOME/logs/launcher-build.log)"
  fi
  install -m 0755 "$target/release/mint" "$launcher.new"
  mv -f "$launcher.new" "$launcher"
fi

# --yes also means that nobody wants to be asked whether to connect with Stem.
if ((ASSUME_YES)); then export MINT_STEM_ADDRESS="${MINT_STEM_ADDRESS-}"; fi

trap - EXIT
exec "$launcher" --home "$MINT_HOME" ${args[@]+"${args[@]}"}
