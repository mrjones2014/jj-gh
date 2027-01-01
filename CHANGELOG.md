# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.3.12](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.3.11...jj-gh-v0.3.12) - 2027-01-01

### Added

- *(cli)* accept `-R|--repository`

### Fixed

- *(pr-create)* Hyperlink PRs when added to existing stack

### Other

- *(jj)* keep the repository path on `JjCli`
- *(deps)* update GitHub GraphQL schema ([#437](https://github.com/mrjones2014/jj-gh/pull/437))
- *(deps)* update GitHub GraphQL schema ([#433](https://github.com/mrjones2014/jj-gh/pull/433))
- *(deps)* bump flexi_logger from 0.31.10 to 0.32.0 ([#424](https://github.com/mrjones2014/jj-gh/pull/424))
- *(deps)* update GitHub GraphQL schema ([#426](https://github.com/mrjones2014/jj-gh/pull/426))

## [0.3.11](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.3.10...jj-gh-v0.3.11) - 2026-12-03

### Fixed

- *(windows)* Fix build error in Windows target

## [0.3.10](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.3.9...jj-gh-v0.3.10) - 2026-12-01

### Added

- *(editor)* Set `JJ_GH=1` in editor env by default
- *(schema)* publish frontmatter schema
- *(pr)* defer creation auto-merge until stacks are linked
- *(pr)* make editor auto-merge stack-aware
- *(pr)* add stack and cancel auto-merge modes
- *(gh)* add stack-aware auto-merge operations

### Fixed

- *(clippy)* expect lint
- *(pr-create)* Push all below current rev in stack before creating PR
- *(stack)* append safely and guard auto-merge cancels
- *(stack)* append safely and validate unstack results

### Other

- *(docs)* add mise installation options
- *(deps)* update GitHub GraphQL schema ([#415](https://github.com/mrjones2014/jj-gh/pull/415))
- *(deps)* bump noyalib from 0.0.58 to 0.0.60 ([#414](https://github.com/mrjones2014/jj-gh/pull/414))
- *(deps)* bump syn ([#413](https://github.com/mrjones2014/jj-gh/pull/413))
- *(ui)* add ui/prompt logging helpers and migrate callers
- *(gh)* expose stack auto-merge state
- *(docs)* Update README.md

## [0.3.9](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.3.8...jj-gh-v0.3.9) - 2026-11-21

### Other

- *(docs)* Add documentation site and write a lot more docs
- *(deps)* update GitHub GraphQL schema ([#388](https://github.com/mrjones2014/jj-gh/pull/388))
- *(deps)* bump the cargo-minor-patch group with 3 updates ([#387](https://github.com/mrjones2014/jj-gh/pull/387))
- *(deps)* update GitHub GraphQL schema ([#384](https://github.com/mrjones2014/jj-gh/pull/384))

## [0.3.8](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.3.7...jj-gh-v0.3.8) - 2026-11-10

### Fixed

- *(pr-fetch)* Remove errant trailing `"` from help text

### Other

- *(docs)* Show literal default value in helptext instead of Rust path
- *(docs)* Update docs + fix typos

## [0.3.7](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.3.6...jj-gh-v0.3.7) - 2026-11-09

### Other

- update Cargo.lock dependencies

## [0.3.6](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.3.5...jj-gh-v0.3.6) - 2026-11-04

### Added

- *(pr-rerun)* Add ability to pause retrying selected PR in watch mode
- *(pr-rerun)* Add `--watch` flag to automatically babysit flaky CI

### Fixed

- *(ui)* Improved and more informative loading spinners

### Other

- *(deps)* bump noyalib from 0.0.57 to 0.0.58 ([#362](https://github.com/mrjones2014/jj-gh/pull/362))
- *(deps)* bump the cargo-minor-patch group with 5 updates ([#361](https://github.com/mrjones2014/jj-gh/pull/361))
- *(deps)* update GitHub GraphQL schema ([#359](https://github.com/mrjones2014/jj-gh/pull/359))

## [0.3.5](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.3.4...jj-gh-v0.3.5) - 2026-10-27

### Fixed

- *(pr-create)* Fold PRs into existing Stack if one exists

### Other

- *(deps)* bump rustls from 0.23.45 to 0.23.46 ([#357](https://github.com/mrjones2014/jj-gh/pull/357))

## [0.3.4](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.3.3...jj-gh-v0.3.4) - 2026-10-26

### Fixed

- *(pr)* Increase diff code fence level to avoid conflicting fences
- *(log)* Clean up logs and always default to INFO log level
- *(deps)* Update gix to 0.90.0
- *(config)* editor now respect's jj's editor config

### Other

- *(deps)* bump gix from 0.88.0 to 0.89.0 ([#349](https://github.com/mrjones2014/jj-gh/pull/349))
- *(deps)* bump noyalib from 0.0.51 to 0.0.57 ([#348](https://github.com/mrjones2014/jj-gh/pull/348))
- *(deps)* bump the cargo-minor-patch group with 3 updates ([#347](https://github.com/mrjones2014/jj-gh/pull/347))
- *(deps)* bump the flake-inputs group with 3 updates ([#340](https://github.com/mrjones2014/jj-gh/pull/340))

## [0.3.3](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.3.2...jj-gh-v0.3.3) - 2026-10-14

### Added

- *(pr)* Make `auto-merge` and `stack` accept revset expressions
- *(pr-create)* Check for private commits ahead of time and bail

### Fixed

- *(pr-rerun)* Improve behavior of `rerun` subcommand
- *(stack)* Push stale head when a PR is unstacked or retargeted       

### Other

- *(deps)* bump gix from 0.87.1 to 0.88.0 ([#330](https://github.com/mrjones2014/jj-gh/pull/330))
- *(deps)* update GitHub GraphQL schema ([#326](https://github.com/mrjones2014/jj-gh/pull/326))

## [0.3.2](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.3.1...jj-gh-v0.3.2) - 2026-10-08

### Added

- *(ci)* add a `stable` branch that points to the newest release

### Other

- *(deps)* bump rustls from 0.23.43 to 0.23.45 ([#324](https://github.com/mrjones2014/jj-gh/pull/324))
- *(deps)* update GitHub GraphQL schema ([#314](https://github.com/mrjones2014/jj-gh/pull/314))

## [0.3.1](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.3.0...jj-gh-v0.3.1) - 2026-09-17

### Added

- *(pr)* Move `print-config-schema` devtool to `jj-gh config schema`

### Fixed

- *(pr)* Mark positional arguments as required
- *(lint)* Fix clippy lints against next Rust version update
- *(pr-stack)* Pass `--no-pager` to `jj log` when rendering log
- *(lint)* Remove unused async
- *(pr-stack)* Accept `-T|--template` CLI flag

### Other

- *(deps)* update GitHub GraphQL schema ([#300](https://github.com/mrjones2014/jj-gh/pull/300))
- *(deps)* bump noyalib from 0.0.27 to 0.0.28 ([#302](https://github.com/mrjones2014/jj-gh/pull/302))
- *(deps)* bump the cargo-minor-patch group with 2 updates ([#301](https://github.com/mrjones2014/jj-gh/pull/301))
- *(deps)* bump noyalib from 0.0.22 to 0.0.27 ([#297](https://github.com/mrjones2014/jj-gh/pull/297))
- *(deps)* update GitHub GraphQL schema ([#294](https://github.com/mrjones2014/jj-gh/pull/294))

## [0.3.0](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.2.10...jj-gh-v0.3.0) - 2026-09-04

### Added

- *(pr-create)* Allow configuring which commit title is generated from
- *(pr-stack)* Allow customizable template and rework UI
- *(pr-stack)* Add automatic/no-args mode to auto-stack local PRs
- *(pr)* Add `jj-gh pr stack` subcommand
- *(pr-restack)* Ensure GitHub PR Stacks are up to date
- *(pr-create)* Automatically create GitHub PR Stacks
- *(pr-create)* Accept multiple revisions to create multiple PRs from
- *(model)* Add APIs for GitHub PR Stacks
- *(completions)* add `nushell` completions
- *(nix)* use `home-manager`'s standard idiom for shell integration

### Fixed

- *(pr-stack)* Make UI more untuitive and easier to understand
- *(ui)* Add terminal hyperlinks, ensure output goes to correct channel
- *(deps)* Update `gix`
- *(pr-create)* use local commit IDs for stack detection
- *(log)* Tweak log spec to avoid unhelpful log noise
- *(help)* Improve help clarity by putting global opts in subheading
- *(pr)* use the correct base revision
- *(ci)* Fix version range to allow dependabot to update it
- *(deps)* update cargo minor and patch
- *(deps)* update rust crate syn to v3
- *(nix)* use `zsh.initContent` instead of `zsh.initExtra`
- *(deps)* update cargo minor and patch
- *(deps)* update cargo minor and patch

### Other

- [**breaking**] Remove `jj-gh pr restack` in favor of `jj-gh pr stack`
- *(lint)* Add ast-grep rule against `use super::*`
- *(api)* Implement logic for detecting stacks
- *(api)* Add Stack info to PR query
- *(deps)* update GitHub GraphQL schema
- *(deps)* bump noyalib from 0.0.18 to 0.0.22 ([#270](https://github.com/mrjones2014/jj-gh/pull/270))
- *(deps)* bump the cargo-minor-patch group with 4 updates ([#269](https://github.com/mrjones2014/jj-gh/pull/269))
- *(deps)* update GitHub GraphQL schema ([#266](https://github.com/mrjones2014/jj-gh/pull/266))
- review
- *(deps)* bump noyalib from 0.0.17 to 0.0.18 ([#261](https://github.com/mrjones2014/jj-gh/pull/261))
- *(dpes)* update GitHub GraphQL schema ([#260](https://github.com/mrjones2014/jj-gh/pull/260))
- *(fmt)* Reformat TOML files with Tombi
- *(deps)* bump noyalib from 0.0.16 to 0.0.17 ([#256](https://github.com/mrjones2014/jj-gh/pull/256))
- *(deps)* lock file maintenance
- *(dpes)* update GitHub GraphQL schema ([#252](https://github.com/mrjones2014/jj-gh/pull/252))
- *(dpes)* update GitHub GraphQL schema ([#241](https://github.com/mrjones2014/jj-gh/pull/241))
- *(dpes)* update GitHub GraphQL schema ([#239](https://github.com/mrjones2014/jj-gh/pull/239))
- *(dpes)* update GitHub GraphQL schema ([#237](https://github.com/mrjones2014/jj-gh/pull/237))
- *(dpes)* update GitHub GraphQL schema

## [0.2.10](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.2.9...jj-gh-v0.2.10) - 2026-07-09

### Fixed

- *(config)* much more robust jj config and git remote resolution
- *(lint)* Resolve lint warning and fix CI check
- *(pr-restack)* Add `is:open` filter to PR queries
- *(deps)* update cargo minor and patch

### Other

- Merge pull request #222 from mrjones2014/renovate/lock-file-maintenance

## [0.2.9](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.2.8...jj-gh-v0.2.9) - 2026-06-23

### Fixed

- *(diffs)* make marker matching robust against misbehaving formatters
- *(deps)* update cargo minor and patch
- *(bookmarks)* Fix logic to use existing bookmark if one exists
- *(editor)* Fix editor option precedence

## [0.2.8](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.2.7...jj-gh-v0.2.8) - 2026-06-15

### Fixed

- *(cli)* prevent shell-arg panic & precedence being wrong in some cases
- *(meta)* Fix package descriptions

## [0.2.7](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.2.6...jj-gh-v0.2.7) - 2026-06-14

### Added

- *(pr)* Add `pr url` subcommand to print URL to a PR by number or rev
- *(pr-create)* Add `--no-edit` option
- *(pr-edit)* Show diffs in edit view
- *(pr-create)* add `--title-template` an `--pick-title` options

### Fixed

- *(editor)* Force editor to run interactively when part of a piped cmd
- *(auth)* Get GH token lazily
- *(log)* Fix logging format

### Other

- *(config)* Make config merging less verbose
- *(docs)* Update README.md
- *(api)* Refactor architecture to abstract repeated algorithms
- *(docs)* Update README.md
- *(docs)* Generate manpage for `jj-gh`

## [0.2.6](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.2.5...jj-gh-v0.2.6) - 2026-06-13

### Added

- *(ci)* Upload binaries to GitHub Releases for `cargo-binstall`
- *(pr-retry-failed)* Add `--all` flag to retry for all local PRs

### Fixed

- *(pr-create)* Don't try to validate PR body
- *(cli)* Simplify logging format to avoid contrast readability issues

### Other

- *(dpes)* update GitHub GraphQL schema
- Merge pull request #184 from mrjones2014/renovate/lock-file-maintenance
- *(deps)* lock file maintenance
- *(deps)* update cargo minor and patch
- *(fmt)* Use turbofish over type ascription

## [0.2.5](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.2.4...jj-gh-v0.2.5) - 2026-06-11

### Fixed

- *(cli)* Clean up config loader and macro, improve responsiveness
- *(cli)* Fix color regression by cleaning up & standardizing cmd runner
- *(jj)* Stream output for cmds where we don't need to parse its STDOUT
- *(log)* Improve logging readability in many areas
- *(remotes)* Detect default remote instead of relying on custom config

### Other

- *(cli)* Reorganize modules
- *(docs)* Clarify details about GitHub tokens
- Merge pull request #164 from mrjones2014/mrj/push-puqtnponxmuw
- *(docs)* update README.md with Usage and Tips and Tricks sections

## [0.2.4](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.2.3...jj-gh-v0.2.4) - 2026-06-05

### Added

- *(pr)* Show upstream owner when creating/editing cross-fork PRs

### Fixed

- *(cli)* Clear spinner when an error is produced

### Other

- update GitHub GraphQL schema
- Merge pull request #155 from mrjones2014/renovate/lock-file-maintenance
- *(deps)* lock file maintenance
- *(deps)* update cargo minor and patch

## [0.2.3](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.2.2...jj-gh-v0.2.3) - 2026-06-04

### Added

- *(pr-create)* Show diffs in editor and strip on submit
- *(pr)* Add `restack` subcommand to interactively update PR base refs

### Fixed

- *(deps)* `serde_yml` -> `noyalib`
- *(ci)* Don't bother running semver checks on CLI crate
- *(auto-merge)* Produce an error when merge queues are enabled on repo
- *(cli)* Use spinner for `pr log`

### Other

- *(config)* Refactor/simplify config/args layering with proc macro

## [0.2.2](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.2.1...jj-gh-v0.2.2) - 2026-06-01

### Fixed

- *(pr)* Fix GraphQL query and vendor schema

## [0.2.1](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.2.0...jj-gh-v0.2.1) - 2026-06-01

### Added

- *(pr)* Add `retry-failed` subcommand (with `rerun` alias)
- *(pr)* Add `edit` subcommand

### Fixed

- *(deps)* `nu_ansi_term` -> `anystyle` since already depend via clap
- *(cli)* Add colors/styles to help output
- *(ci)* Use Cachix for CI caching
- *(template)* Add a way to add static content to PR body template

### Other

- *(docs)* Add CONTRIBUTING.md
- *(auth)* Put auth args in global arguments

## [0.2.0](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.1.3...jj-gh-v0.2.0) - 2026-05-29

### Added

- *(pr)* [**breaking**] Use jj templates for `pr fetch` and PR body

### Fixed

- *(nix)* Validate home-manager module opts against Rust `Config` struct

### Other

- *(jj)* Extract reusable template-alias config injection
- *(docs)* Add note about nerdfont support in pager

## [0.1.3](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.1.2...jj-gh-v0.1.3) - 2026-05-28

### Fixed

- *(api)* Use GraphQL for finding open PR for revision
- *(docs)* Update permissions section
- *(changelog)* Make release-plz consider `hm-module.nix`
- *(auth)* Use test abstractions to avoid running real process in tests
- *(remotes)* Make remotes configurable
- *(auth)* Allow `gh auth token` to be used for authentication
- *(completions)* Split comments so completions have concise description
- *(auto-merge)* Fix auto-merge failing when merge queues are enabled

### Other

- *(deps)* Update serde_yml
- *(graphql)* Organize queries and make code more consistent

## [0.1.2](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.1.1...jj-gh-v0.1.2) - 2026-05-27

### Added

- *(pr-create)* Add `reviewers` to frontmatter fields
- *(cli)* Add completions
- *(cli)* Add completions when invoked as a `jj` alias

### Fixed

- *(git)* Use `gix` crate to resolve git configs and such
- *(pr-log)* Fix missing PRs for locally diverged bookmarks
- *(pr)* Remove extraneous newline when opening editor

## [0.1.1](https://github.com/mrjones2014/jj-gh/compare/jj-gh-v0.1.0...jj-gh-v0.1.1) - 2026-05-26

### Fixed

- *(cli)* Support tokens from `GH_TOKEN` and `JJ_GH_TOKEN` env vars

## [0.1.0](https://github.com/mrjones2014/jj-gh/releases/tag/jj-gh-v0.1.0) - 2026-05-25

### Added

- *(ci)* Setup `release-plz` to publish to crates.io
- *(pr-log)* Show whether auto-merge is enabled
- *(pr-log)* Show merge status in `pr log` default template
- *(log)* Use nerdfont icons in default template
- *(cli)* Add `pr log` subcommand
- *(docs)* Auto generate docs
- *(cli)* Prettier log format
- *(nix)* Add home-manager module
- *(cli)* Add feature to fetch PRs across forks
- *(ci)* Use `cargo-udeps`
- *(ci)* Add nix cache action
- *(cli)* Use `trunk()` revset to detect default branch
- *(pr)* End-to-end `pr create` orchestrator
- *(gh)* GitHub API client and PR target resolution
- *(jj)* Read layer for revs, bookmarks, and remotes
- *(config)* Implement configuration and `gh-askpass` functionality
- *(cli)* Initial setup

### Fixed

- *(docs)* Fix `jj` alias in example docs
- *(cli)* Fix boolean argument parsing and config layering
- *(treefmt)* Format `*.gql` files with prettier
- *(graphql)* Use search query to pull PRs more precisely
- *(lints)* Show warnings normally in LSP but deny in flake checks
- *(alias)* Fix how `jj` alias is set up
- *(alias)* Fix how `jj` alias is set up
- *(docs)* Fix `jj` alias docs for manual install
- *(cli)* Fix boolean option handling
- *(cli)* Fix help text
- move graphql-validate script out of nix/ directory
- *(docs)* Fix home-manager module
- *(docs)* Fix home-manager module
- *(nix)* Fix home-manager module definition
- *(docs)* Fix home-manager module docs
- *(template)* Add additional newline
- *(pr)* Fix open PR resolution w.r.t forks vs. not fork
- *(config)* Use `jj` to resolve canonical config files
- *(config)* Use `[jj-gh]` key for config
- *(ci)* Allow dispatching manually
- *(ci)* Add correct permissions for caching
- *(ci)* Run on correct branch

### Other

- *(pr)* Add utility to lookup PR from number or revision
- *(cli)* Improve `pr` module organization
- *(cli)* Simplify argument handling by using `figment` more
- *(ci)* Automated flake.lock updates
- *(tools)* Set up treefmt.nix
- *(docs)* Document required GitHub token permissions
- *(cli)* Consistently use `tokio::process:Command`
- *(docs)* Document using nix to build
- *(cli)* Use dispatcher pattern for `pr` subcommand
- *(docs)* Add README.md
- *(cli)* Drop dependency on `git` on `$PATH`
- *(ci)* Add GitHub Actions
