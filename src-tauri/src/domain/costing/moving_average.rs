//! Moving Average costing (`ADR-013`, spec §10).
//!
//! # The rule
//!
//! ```text
//! cost_removed = ceil( U · T / Q )
//! ```
//!
//! with `T` the total cost held (minor), `Q` the quantity on hand, and `U` the
//! units being removed. Ceiling only — the fraction is never kept.
//!
//! # Why no remainder column is needed
//!
//! The property that makes the rule safe is that the removed cost can never
//! exceed the total:
//!
//! 1. `U ≤ Q`, so `U · T / Q ≤ T`. `T` is a non-negative integer and the result
//!    is a ceiling of something at most `T`, so `cost_removed ≤ T`. Therefore
//!    `new_T = T − cost_removed ≥ 0` — the balance never goes negative.
//! 2. At `Q = 1`, `U = 1`: `cost_removed = ceil(T) = T` and `new_T = 0`.
//!    The sum of everything ever removed equals the original `T` exactly.
//!
//! Together these rule out cumulative drift, so a remainder column would carry no
//! information — which is why `ADR-013` rejects one.
//!
//! # The accepted cost of the ceiling
//!
//! Rounding up errs *against* profit by at most one piastre per line. That is the
//! intended direction: a phantom profit is worse than a piastre of missing
//! margin.

use crate::domain::costing::{ceil_div, CostError};

/// A stock position under Moving Average: how much it holds and what that
/// costs, in minor units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AveragePosition {
    /// Total cost held, minor units.
    pub total_cost_minor: i64,
    /// Quantity on hand.
    pub on_hand: i64,
}

impl AveragePosition {
    /// An empty position.
    pub const EMPTY: Self = Self {
        total_cost_minor: 0,
        on_hand: 0,
    };

    /// Build a position, refusing negative inputs rather than normalising them.
    pub fn new(total_cost_minor: i64, on_hand: i64) -> Result<Self, CostError> {
        if total_cost_minor < 0 {
            return Err(CostError::NegativeTotal);
        }
        if on_hand < 0 {
            return Err(CostError::NegativeQuantity);
        }
        Ok(Self {
            total_cost_minor,
            on_hand,
        })
    }

    /// The average unit cost, ceilinged — the number a caller quotes.
    ///
    /// An empty position has no average cost, so it is `None` rather than zero.
    /// Zero would be a real price, and the panel must not show a free product
    /// that merely has no stock.
    pub fn unit_cost_minor(&self) -> Option<i64> {
        if self.on_hand == 0 {
            return None;
        }
        ceil_div(i128::from(self.total_cost_minor), self.on_hand).ok()
    }

    /// Remove `units`, returning what was removed and what remains.
    ///
    /// One transaction of arithmetic: both numbers come from the same call, so a
    /// caller cannot record the cost without recording the new balance, or the
    /// reverse.
    pub fn remove(&self, units: i64) -> Result<Removal, CostError> {
        if units == 0 {
            return Err(CostError::ZeroUnits);
        }
        if units < 0 {
            return Err(CostError::NegativeQuantity);
        }
        if units > self.on_hand {
            return Err(CostError::InsufficientStock {
                requested: units,
                available: self.on_hand,
            });
        }
        if self.on_hand == 0 {
            return Err(CostError::InsufficientStock {
                requested: units,
                available: 0,
            });
        }

        // i128 intermediate: `units * total_cost_minor` overflows i64 long
        // before the quantity itself does.
        let numerator = i128::from(units) * i128::from(self.total_cost_minor);
        let cost_removed_minor = ceil_div(numerator, self.on_hand)?;

        let remaining_minor = self
            .total_cost_minor
            .checked_sub(cost_removed_minor)
            .ok_or(CostError::Overflow)?;

        let remaining = Self {
            total_cost_minor: remaining_minor,
            on_hand: self.on_hand - units,
        };

        Ok(Removal {
            cost_removed_minor,
            remaining,
        })
    }

    /// Receive stock at a known unit cost, extending the position.
    ///
    /// Receiving is the one operation where the amount is known exactly, so it
    /// is added without rounding: there is no fraction to round.
    pub fn receive(&self, units: i64, unit_cost_minor: i64) -> Result<Self, CostError> {
        if units < 0 {
            return Err(CostError::NegativeQuantity);
        }
        if unit_cost_minor < 0 {
            return Err(CostError::NegativeTotal);
        }
        let added = units
            .checked_mul(unit_cost_minor)
            .ok_or(CostError::Overflow)?;
        let total = self
            .total_cost_minor
            .checked_add(added)
            .ok_or(CostError::Overflow)?;
        let on_hand = self.on_hand.checked_add(units).ok_or(CostError::Overflow)?;
        Ok(Self {
            total_cost_minor: total,
            on_hand,
        })
    }

    /// Set the position to a counted quantity, valuing the difference at the
    /// current average (owner decision D12).
    ///
    /// A stocktake has no cost of its own, so the only figure available for the
    /// difference is what the shop already holds: the current average. That keeps
    /// two things true at once — the average does not drift because of a count,
    /// and the value stays consistent with the quantity that is now on the shelf.
    ///
    /// Refusals are all fail-closed. A negative count is a typo, not a
    /// correction. A count equal to the book is not a correction either: posting
    /// a zero movement would put a row in the ledger that says nothing happened,
    /// and an audit that cannot tell a real adjustment from a no-op is an audit
    /// nobody can rely on.
    pub fn adjust_to_count(&self, counted: i64) -> Result<Adjustment, CostError> {
        if counted < 0 {
            return Err(CostError::NegativeQuantity);
        }
        let delta = counted
            .checked_sub(self.on_hand)
            .ok_or(CostError::Overflow)?;
        if delta == 0 {
            return Err(CostError::ZeroUnits);
        }

        // The average, ceiled exactly as a removal values it, so the unit cost on
        // the adjustment ledger row is the same number a sale of those units
        // would have cost.
        let unit_cost_minor = self.unit_cost_minor().ok_or(CostError::NoAverageCost)?;
        let cost_delta_minor = delta
            .checked_mul(unit_cost_minor)
            .ok_or(CostError::Overflow)?;
        let total_cost_minor = self
            .total_cost_minor
            .checked_add(cost_delta_minor)
            .ok_or(CostError::Overflow)?;
        if total_cost_minor < 0 {
            // Only reachable through a position that was already inconsistent.
            // Storing it would put a negative value on the shelf.
            return Err(CostError::NegativeTotal);
        }

        Ok(Adjustment {
            unit_cost_minor,
            quantity_delta: delta,
            cost_delta_minor,
            position: Self {
                total_cost_minor,
                on_hand: counted,
            },
        })
    }
}

/// What a stocktake changed, and what it left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Adjustment {
    /// The current average, which is what the difference is valued at (D12).
    pub unit_cost_minor: i64,
    /// Signed: negative when the count found less than the book held.
    pub quantity_delta: i64,
    /// The value of `quantity_delta` at `unit_cost_minor`.
    pub cost_delta_minor: i64,
    /// The position afterwards, for the caller to store.
    pub position: AveragePosition,
}

/// What one removal cost and what it left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Removal {
    /// Cost attributed to the units removed, minor units.
    pub cost_removed_minor: i64,
    /// The position afterwards.
    pub remaining: AveragePosition,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_is_valued_at_the_current_average_and_the_average_does_not_move() {
        // D12: the difference is valued at what the shop already holds, which
        // leaves the average exactly where it was.
        let position = AveragePosition::new(1000, 10).unwrap();
        let adjustment = position.adjust_to_count(7).unwrap();
        assert_eq!(adjustment.quantity_delta, -3);
        assert_eq!(adjustment.unit_cost_minor, 100);
        assert_eq!(adjustment.cost_delta_minor, -300);
        assert_eq!(adjustment.position.on_hand, 7);
        assert_eq!(adjustment.position.total_cost_minor, 700);
        assert_eq!(adjustment.position.unit_cost_minor(), Some(100));
    }

    #[test]
    fn a_count_equal_to_the_book_is_refused_rather_than_posted_as_zero() {
        let position = AveragePosition::new(1000, 10).unwrap();
        assert_eq!(position.adjust_to_count(10), Err(CostError::ZeroUnits));
        // Counting to zero IS a change — everything left the shelf.
        assert_eq!(position.adjust_to_count(0).map(|a| a.quantity_delta), Ok(-10));
    }

    #[test]
    fn a_negative_count_is_refused() {
        let position = AveragePosition::new(1000, 10).unwrap();
        assert_eq!(
            position.adjust_to_count(-1),
            Err(CostError::NegativeQuantity)
        );
    }

    #[test]
    fn finding_stock_where_the_book_holds_none_is_refused() {
        // Nothing on hand means no average to value the surplus at. Refused, so
        // the shop is never told its stock is worth zero or worth a guess.
        let empty = AveragePosition::new(0, 0).unwrap();
        assert_eq!(empty.adjust_to_count(5), Err(CostError::NoAverageCost));
    }

    #[test]
    fn removal_is_ceiling_of_the_average() {
        // 10 units costing 1500 total → 150 each; sell 3 → exactly 450.
        let position = AveragePosition::new(1500, 10).unwrap();
        let removal = position.remove(3).unwrap();
        assert_eq!(removal.cost_removed_minor, 450);
        assert_eq!(removal.remaining.total_cost_minor, 1050);
        assert_eq!(removal.remaining.on_hand, 7);
    }

    #[test]
    fn fraction_rounds_up_never_down() {
        // 100 over 3 → 33.33 each; selling 1 costs 34, not 33.
        let position = AveragePosition::new(100, 3).unwrap();
        assert_eq!(position.unit_cost_minor(), Some(34));
        assert_eq!(position.remove(1).unwrap().cost_removed_minor, 34);
    }

    #[test]
    fn selling_the_last_unit_empties_the_balance_exactly() {
        // ADR-013 claim 2: at Q=1 the removal is exactly T and nothing is left.
        let position = AveragePosition::new(1234, 1).unwrap();
        let removal = position.remove(1).unwrap();
        assert_eq!(removal.cost_removed_minor, 1234);
        assert_eq!(removal.remaining.total_cost_minor, 0);
        assert_eq!(removal.remaining.on_hand, 0);
    }

    #[test]
    fn cost_removed_never_exceeds_the_total() {
        // ADR-013 claim 1, swept over quantities that divide unevenly.
        for on_hand in 1..=17i64 {
            for units in 1..=on_hand {
                let position = AveragePosition::new(1000, on_hand).unwrap();
                let removal = position.remove(units).unwrap();
                assert!(
                    removal.cost_removed_minor <= position.total_cost_minor,
                    "removal {removal:?} exceeded total on_hand={on_hand} units={units}"
                );
                assert!(removal.remaining.total_cost_minor >= 0);
            }
        }
    }

    #[test]
    fn everything_ever_sold_sums_to_the_original_total() {
        // No cumulative drift: selling one unit at a time, until empty, must
        // consume the total exactly.
        let mut position = AveragePosition::new(1000, 7).unwrap();
        let original = position.total_cost_minor;
        let mut spent = 0i64;
        while position.on_hand > 0 {
            let removal = position.remove(1).unwrap();
            spent += removal.cost_removed_minor;
            position = removal.remaining;
        }
        assert_eq!(spent, original);
    }

    #[test]
    fn empty_position_has_no_average_not_a_free_one() {
        let position = AveragePosition::EMPTY;
        assert_eq!(position.unit_cost_minor(), None);
    }

    #[test]
    fn removing_more_than_held_is_refused() {
        let position = AveragePosition::new(500, 3).unwrap();
        assert_eq!(
            position.remove(4),
            Err(CostError::InsufficientStock {
                requested: 4,
                available: 3
            })
        );
    }

    #[test]
    fn removing_zero_units_is_not_a_costing_operation() {
        let position = AveragePosition::new(500, 3).unwrap();
        assert_eq!(position.remove(0), Err(CostError::ZeroUnits));
    }

    #[test]
    fn negative_inputs_are_refused() {
        assert_eq!(AveragePosition::new(-1, 5), Err(CostError::NegativeTotal));
        assert_eq!(AveragePosition::new(100, -1), Err(CostError::NegativeQuantity));
    }

    #[test]
    fn receiving_adds_exactly_without_rounding() {
        let position = AveragePosition::new(300, 3).unwrap();
        let after = position.receive(5, 120).unwrap();
        assert_eq!(after.total_cost_minor, 900);
        assert_eq!(after.on_hand, 8);
    }

    #[test]
    fn large_intermediate_does_not_overflow_i64() {
        // The stored total fits comfortably in i64, but the intermediate
        // `units × total_cost_minor` does not: 3_000_000_000 units out of
        // 3_000_000_000 held, at 8_000_000_000 minor total, is 2.4e19 — well past
        // i64::MAX (~9.22e18). A naive i64 multiply would wrap negative and
        // produce a nonsense cost; the i128 intermediate keeps it exact.
        let position = AveragePosition::new(8_000_000_000, 3_000_000_000).unwrap();
        let removal = position.remove(3_000_000_000).unwrap();
        assert_eq!(removal.cost_removed_minor, 8_000_000_000);
        assert_eq!(removal.remaining.total_cost_minor, 0);
        assert_eq!(removal.remaining.on_hand, 0);
    }
}