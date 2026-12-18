<!--
Sync Impact Report
==================
Version change: (unversioned template) → 1.0.0
Bump rationale: MAJOR (initial ratification). First concrete constitution replacing the
placeholder template; establishes the baseline governance for the project.

Modified principles (template placeholder → new title):
  - [PRINCIPLE_1_NAME] → I. Code Quality Is a Requirement
  - [PRINCIPLE_2_NAME] → II. Test-First Development (NON-NEGOTIABLE)
  - [PRINCIPLE_3_NAME] → III. Meaningful, Reliable Tests
  - [PRINCIPLE_4_NAME] → IV. Maintainability Through Simplicity
  - [PRINCIPLE_5_NAME] → V. Explicit Contracts and Living Documentation

Added sections:
  - Quality Gates (was [SECTION_2_NAME])
  - Development Workflow & Review (was [SECTION_3_NAME])
  - Governance (filled)

Removed sections: none

Templates reviewed (not modified; they read the constitution at runtime):
  - .specify/templates/plan-template.md      ✅ Constitution Check gate reads these principles
  - .specify/templates/spec-template.md      ✅ no change required
  - .specify/templates/tasks-template.md     ✅ test-first ordering consistent with Principle II

Follow-up TODOs:
  - Project name "ChimpIDE" inferred from repository folder "chimpide"; correct casing if needed.
  - Language/tooling-specific commands (linter, formatter, coverage tool) are intentionally not
    named: the repository has no source yet. Pin them in the plan of the first feature.
-->

# ChimpIDE Constitution

## Core Principles

### I. Code Quality Is a Requirement

Quality is part of "done", not a later cleanup phase.

- All code MUST pass the project's configured formatter and linter with zero errors before merge.
  New warnings MUST NOT be introduced; suppressions MUST be local and carry a one-line reason.
- Names MUST describe intent (what and why), not implementation detail. Abbreviations are
  allowed only when they are standard in the domain.
- Each function, method, or module MUST have a single, statable responsibility. A unit whose
  purpose cannot be described in one sentence MUST be split.
- Dead code, commented-out code, and unused dependencies MUST be removed, not left behind.
- Errors MUST be handled or propagated explicitly. Swallowing an exception or ignoring an error
  return without a documented reason is prohibited.
- Compiler/type-checker strictness MUST be enabled at the highest practical level for the
  language in use.

**Rationale**: Consistent, readable code lowers the cost of every future change and review.
Automated enforcement removes style debates from code review.

### II. Test-First Development (NON-NEGOTIABLE)

- For every behavior change, a failing test that expresses the expected behavior MUST be written
  and observed to fail before the implementation is written (Red → Green → Refactor).
- Every bug fix MUST include a regression test that fails without the fix.
- Refactoring MUST NOT change behavior and MUST keep the full test suite green throughout.
- Tasks lists produced from plans MUST order test tasks before the implementation tasks they
  cover.

**Rationale**: Writing the test first forces a clear definition of the behavior, proves the test
can detect failure, and produces a design that is testable by construction.

### III. Meaningful, Reliable Tests

- Tests MUST verify observable behavior through public interfaces, not private implementation
  details, so that refactoring does not require rewriting tests.
- The test suite MUST be layered: fast, isolated unit tests for logic; integration tests for
  boundaries (file system, network, database, process, inter-module contracts); and end-to-end
  tests only for critical user journeys.
- Every new public contract or change to an existing contract MUST have a contract or
  integration test.
- Tests MUST be deterministic. Time, randomness, network, and environment MUST be controlled or
  injected. A flaky test MUST be fixed or quarantined with a tracked issue within one working
  day of detection; it MUST NOT be silently retried.
- New and changed code MUST reach at least 80% line coverage, and overall coverage MUST NOT
  decrease in a merge. Coverage is a floor, not a goal: untested critical paths are a defect even
  when the percentage is met.
- Each test MUST have a name stating the scenario and expected outcome, and MUST follow an
  Arrange–Act–Assert (or Given–When–Then) structure.

**Rationale**: Tests are only valuable when they are trusted. Flaky or implementation-coupled
tests erode confidence and slow change rather than enabling it.

### IV. Maintainability Through Simplicity

- Start with the simplest design that satisfies the current specification (YAGNI). Speculative
  generality, unused extension points, and premature optimization are prohibited.
- Every added abstraction layer, pattern, or third-party dependency MUST be justified in the
  plan's Complexity Tracking section with the simpler alternative that was rejected and why.
- Modules MUST have clear boundaries with dependencies pointing in one direction; circular
  dependencies are prohibited.
- Duplication MAY be tolerated until a third occurrence; at that point it MUST be extracted.
- Functions SHOULD stay small enough to read without scrolling; a reviewer MAY require a split
  when a unit is hard to follow, and the author MUST justify declining.
- Technical debt taken on deliberately MUST be recorded as a tracked item with the reason and a
  proposed remedy.

**Rationale**: The dominant lifetime cost of software is change. Simple, well-bounded code is the
cheapest to understand, test, and modify.

### V. Explicit Contracts and Living Documentation

- Every public interface (API, command, module export, file format, configuration key) MUST
  have a documented contract: inputs, outputs, errors, and side effects.
- Breaking changes to a public contract MUST be identified as such, versioned using semantic
  versioning, and accompanied by migration notes.
- Comments MUST explain *why*, not restate *what* the code does.
- Documentation (README, quickstart, contracts) MUST be updated in the same change that alters
  the behavior it describes. Stale documentation is treated as a defect.
- Failures MUST surface actionable diagnostics: structured logs or error messages that state
  what failed, with which input, and what the caller can do.

**Rationale**: Explicit contracts let components evolve independently and let new contributors
work safely without tribal knowledge.

## Quality Gates

A change MUST NOT be merged unless every gate below passes. Gates MUST be automated in CI where
technically possible; manual gates MUST be checked in review.

1. **Build**: The project builds cleanly with no new compiler or type-checker warnings.
2. **Static analysis**: Formatter and linter pass with zero errors.
3. **Tests**: The full automated suite passes; no test is skipped without a tracked issue.
4. **Coverage**: New/changed code ≥ 80% line coverage; overall coverage does not decrease.
5. **Contracts**: Contract/integration tests exist for every new or changed public interface.
6. **Documentation**: Affected docs and contracts are updated in the same change.
7. **Constitution Check**: The feature plan's Constitution Check passes, or every deviation is
   recorded in Complexity Tracking with justification.

## Development Workflow & Review

- Work proceeds through the Spec Kit flow: specify → (clarify) → plan → tasks → implement. The
  plan MUST include a Constitution Check before design and re-check it after design.
- Changes MUST be small and focused: one logical change per commit/pull request. Unrelated
  refactors MUST be submitted separately.
- Every change MUST be reviewed by at least one person other than the author before merge.
  Reviewers MUST verify compliance with these principles, not only correctness.
- Commits MUST have descriptive messages stating what changed and why.
- The main branch MUST always be in a releasable state; direct pushes to it are prohibited.

## Governance

- This constitution supersedes all other development practices and conventions for this
  project. Where guidance conflicts, the constitution wins.
- **Amendments** MUST be proposed as a change to this file that states the motivation, the
  affected principles, and any migration needed for existing code or in-flight features.
  Amendments require review and approval under the same process as any other change.
- **Versioning** follows semantic versioning:
  - MAJOR: removal or backward-incompatible redefinition of a principle or governance rule.
  - MINOR: a new principle or section, or materially expanded guidance.
  - PATCH: clarifications, wording, and typo fixes with no change in meaning.
- **Compliance review**: Every plan MUST pass the Constitution Check gate, and every pull
  request review MUST confirm compliance. Any deviation MUST be justified in writing in the
  plan's Complexity Tracking section; unjustified complexity is grounds to reject a change.
- The constitution SHOULD be reviewed at least once per quarter for relevance; thresholds (such
  as coverage) MAY be adjusted only through the amendment process.

**Version**: 1.0.0 | **Ratified**: 2026-12-16 | **Last Amended**: 2026-12-16
