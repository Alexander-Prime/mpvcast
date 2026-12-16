# 6. Client page in Preact

Date: 2026-12-15

## Status

Accepted

## Context

The client page started as one hand-written script that updated the DOM
directly. Every change of state meant finding the affected nodes and
rewriting them, and rebuilding the queue list on each update replaced the
buttons under a finger mid-tap, which needed a change check to prevent. The
interface is about to grow: queue reordering, item removal and more dialogs
are planned.

The project keeps dependencies minimal. The usual JavaScript toolchain (npm,
node_modules, a bundler configured through plugins) would be the largest
thing in it.

The page may later move to a codebase of its own, so how it is built should
stay separate from how the server is built.

## Decision

The page is written in Preact with JSX, one component per file under
`client/`. Preact renders from the latest state the events stream delivers,
and its diffing keeps unchanged nodes in place.

Preact is vendored under `client/vendor/preact`: its core, hooks and JSX
runtime modules, their `package.json` files and its licence, copied
unmodified from the published package. The page works with no internet
connection, and nothing is downloaded at build time.

esbuild bundles and minifies the page into one script and one stylesheet.
It is a single binary from nixpkgs. Its alias option maps `preact` imports
to the vendored copy, so no package manager is involved. Cargo runs it from
`build.rs` whenever anything under `client/` changes, and the server embeds
the output, so the binary stays self-contained and its page always matches
its source.

## Consequences

Components describe what the page shows for a given state, and updates no
longer need code that guards against rebuilding nodes.

Building mpvcast needs esbuild on the PATH. The dev shell and the Nix
package both provide it.

A change to the page recompiles the server crate, which takes a few
seconds.

Updating Preact means replacing the vendored files with those from a newer
release by hand.

The page's behaviour is covered by tests that drive it in headless Firefox,
so they hold however the page is implemented.
