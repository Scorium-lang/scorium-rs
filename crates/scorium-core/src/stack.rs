//! Stack growth for the recursive parts of the toolchain: the parser, the
//! evaluator and the formatter. Each recursion step goes through [`grow`],
//! which moves onto a new heap-allocated stack segment when the current
//! one is nearly used up. That makes the configured nesting and
//! function-call depths the only bounds on recursion; the host thread's
//! stack size does not matter (spec section 3: no program and no
//! configured limit may overflow the host stack).

/// Grow when less than this much stack is left. A debug-build recursion
/// step (one nesting level, or one Scorium `fn` call) can use several
/// tens of KiB across its frames, so leave a generous margin.
const RED_ZONE: usize = 256 * 1024;

/// Size of each new stack segment.
const SEGMENT: usize = 4 * 1024 * 1024;

/// Runs `f`, first switching to a fresh stack segment if the current
/// stack has less than the red zone left.
#[doc(hidden)]
pub fn grow<R>(f: impl FnOnce() -> R) -> R {
    stacker::maybe_grow(RED_ZONE, SEGMENT, f)
}
