//! The per-block script instruction budget.
//!
//! Exhaustion is latched: once the budget runs out, every later check
//! fails until the next reset. Lua's `pcall`/`xpcall` catch any error,
//! including the one the instruction hook raises, so the latch is what
//! lets the sandbox's wrapped `pcall`/`xpcall` re-raise it and keep a
//! script from swallowing its own limit.

use std::cell::Cell;
use std::rc::Rc;

pub(crate) const BUDGET_MESSAGE: &str = "script exceeded its instruction budget (sandbox execution limit)";
pub(crate) const MEMORY_MESSAGE: &str = "script exceeded its memory limit (sandbox execution limit)";

#[derive(Clone)]
pub(crate) struct Budget {
    limit: u64,
    remaining: Rc<Cell<u64>>,
    /// The message to re-raise once a limit has run out.
    exhausted: Rc<Cell<Option<&'static str>>>,
}

impl Budget {
    pub(crate) fn new(limit: u64) -> Self {
        Self { limit, remaining: Rc::new(Cell::new(limit)), exhausted: Rc::new(Cell::new(None)) }
    }

    pub(crate) fn reset(&self) {
        self.remaining.set(self.limit);
        self.exhausted.set(None);
    }

    /// Steps left before exhaustion (`0` once exhausted).
    pub(crate) fn remaining(&self) -> u64 {
        if self.exhausted.get().is_some() {
            0
        } else {
            self.remaining.get()
        }
    }

    /// Spends `steps`, failing (and latching) when they use up what is left.
    pub(crate) fn charge(&self, steps: u64) -> mlua::Result<()> {
        self.check()?;
        let remaining = self.remaining.get();
        if steps >= remaining {
            return Err(self.exhaust());
        }
        self.remaining.set(remaining - steps);
        Ok(())
    }

    /// Fails if the budget has already run out.
    pub(crate) fn check(&self) -> mlua::Result<()> {
        match self.exhausted.get() {
            Some(message) => Err(mlua::Error::RuntimeError(message.into())),
            None => Ok(()),
        }
    }

    /// Marks the budget as spent and returns the error to raise.
    pub(crate) fn exhaust(&self) -> mlua::Error {
        self.remaining.set(0);
        self.exhausted.set(Some(BUDGET_MESSAGE));
        mlua::Error::RuntimeError(BUDGET_MESSAGE.into())
    }

    /// Latches a memory-limit failure the same way, so `pcall` cannot
    /// swallow it either.
    pub(crate) fn exhaust_memory(&self) -> mlua::Error {
        self.exhausted.set(Some(MEMORY_MESSAGE));
        mlua::Error::RuntimeError(MEMORY_MESSAGE.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exhaustion_is_latched_until_reset() {
        let budget = Budget::new(10);
        assert!(budget.charge(5).is_ok());
        assert!(budget.charge(5).is_err());
        assert!(budget.check().is_err());
        assert!(budget.charge(0).is_err());
        budget.reset();
        assert!(budget.check().is_ok());
        assert!(budget.charge(9).is_ok());
    }
}
