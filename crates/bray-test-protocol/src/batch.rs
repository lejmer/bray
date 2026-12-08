use std::collections::BTreeMap;

const MAXIMUM_BATCH_PLAN_COUNT: usize = 64;
/// Maximum encoded bytes accepted for one external batch request document.
pub const MAXIMUM_TEST_BATCH_REQUEST_BYTES: usize = 256 * 1024;
/// Maximum UTF-8 bytes in one stable plan identity.
pub const MAXIMUM_TEST_BATCH_PLAN_IDENTITY_BYTES: usize = 64;
/// Maximum selection filters carried by one plan.
pub const MAXIMUM_TEST_BATCH_PLAN_FILTERS: usize = 64;
/// Maximum UTF-8 bytes in one selection filter.
pub const MAXIMUM_TEST_BATCH_FILTER_BYTES: usize = 256;
const MAXIMUM_TEST_BATCH_TEXT_BYTES: usize = 64 * 1024;

/// One ordered native test execution over a shared freshly built host.
#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serialization", derive(serde::Deserialize, serde::Serialize))]
#[cfg_attr(feature = "serialization", serde(deny_unknown_fields))]
pub struct TestBatchPlan {
    identity: String,
    filters: Vec<String>,
    maximum_concurrency: usize,
    timeout_milliseconds: Option<u64>,
}

impl TestBatchPlan {
    /// Creates one plan when its identity, filters, and worker count satisfy protocol limits.
    pub fn try_new(
        identity: impl Into<String>,
        filters: impl IntoIterator<Item = String>,
        maximum_concurrency: usize,
        timeout_milliseconds: Option<u64>,
    ) -> Result<Self, TestBatchPlanError> {
        let plan = Self {
            identity: identity.into(),
            filters: filters.into_iter().collect(),
            maximum_concurrency,
            timeout_milliseconds,
        };

        plan.validate()?;

        Ok(plan)
    }

    /// Returns the stable plan identity.
    pub fn identity(&self) -> &str {
        &self.identity
    }

    /// Returns ordered selection filters.
    pub fn filters(&self) -> &[String] {
        &self.filters
    }

    /// Returns the maximum runner concurrency.
    pub const fn maximum_concurrency(&self) -> usize {
        self.maximum_concurrency
    }

    /// Returns the per-test timeout in milliseconds when bounded.
    pub const fn timeout_milliseconds(&self) -> Option<u64> {
        self.timeout_milliseconds
    }

    fn validate(&self) -> Result<(), TestBatchPlanError> {
        if self.identity.is_empty() {
            return Err(TestBatchPlanError::EmptyIdentity);
        }

        if self.identity.len() > MAXIMUM_TEST_BATCH_PLAN_IDENTITY_BYTES {
            return Err(TestBatchPlanError::IdentityTooLong {
                length: self.identity.len(),
                maximum: MAXIMUM_TEST_BATCH_PLAN_IDENTITY_BYTES,
            });
        }

        if let Some(offset) = self
            .identity
            .bytes()
            .position(|byte| !(byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'))
        {
            return Err(TestBatchPlanError::IdentityCharacter { offset });
        }

        if self.maximum_concurrency == 0 {
            return Err(TestBatchPlanError::NoWorkers);
        }

        if self.filters.len() > MAXIMUM_TEST_BATCH_PLAN_FILTERS {
            return Err(TestBatchPlanError::TooManyFilters {
                count: self.filters.len(),
                maximum: MAXIMUM_TEST_BATCH_PLAN_FILTERS,
            });
        }

        for (filter, text) in self.filters.iter().enumerate() {
            if text.is_empty() {
                return Err(TestBatchPlanError::EmptyFilter { filter });
            }

            if text.len() > MAXIMUM_TEST_BATCH_FILTER_BYTES {
                return Err(TestBatchPlanError::FilterTooLong {
                    filter,
                    length: text.len(),
                    maximum: MAXIMUM_TEST_BATCH_FILTER_BYTES,
                });
            }
        }

        Ok(())
    }
}

/// The exact protocol limit that one test batch plan violates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TestBatchPlanError {
    /// The plan identity is empty.
    EmptyIdentity,
    /// The plan identity is longer than the protocol allows.
    IdentityTooLong {
        length: usize,
        maximum: usize,
    },
    /// The plan identity has a byte other than a lowercase ASCII letter, digit, or `-` at this offset.
    IdentityCharacter {
        offset: usize,
    },
    /// The plan requests no execution workers.
    NoWorkers,
    /// The plan has more selection filters than the protocol allows.
    TooManyFilters {
        count: usize,
        maximum: usize,
    },
    /// The selection filter at this position is empty.
    EmptyFilter {
        filter: usize,
    },
    /// The selection filter at this position is longer than the protocol allows.
    FilterTooLong {
        filter: usize,
        length: usize,
        maximum: usize,
    },
}

/// Ordered execution plans sharing one freshly built set of test hosts.
#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serialization", derive(serde::Deserialize, serde::Serialize))]
#[cfg_attr(feature = "serialization", serde(deny_unknown_fields))]
pub struct TestBatchRequest {
    plans: Vec<TestBatchPlan>,
}

impl TestBatchRequest {
    /// Creates a finite nonempty batch with unique identities and bounded aggregate text.
    pub fn try_new(plans: impl IntoIterator<Item = TestBatchPlan>) -> Result<Self, TestBatchRequestError> {
        let request = Self { plans: plans.into_iter().collect() };

        request.validate()?;

        Ok(request)
    }

    /// Validates data decoded at an external serialization boundary.
    pub fn validate(&self) -> Result<(), TestBatchRequestError> {
        let plans = &self.plans;

        if plans.is_empty() {
            return Err(TestBatchRequestError::NoPlans);
        }

        if plans.len() > MAXIMUM_BATCH_PLAN_COUNT {
            return Err(TestBatchRequestError::TooManyPlans {
                count: plans.len(),
                maximum: MAXIMUM_BATCH_PLAN_COUNT,
            });
        }

        let mut identities = BTreeMap::new();
        let mut text_bytes = 0_usize;

        for (index, plan) in plans.iter().enumerate() {
            plan.validate().map_err(|error| TestBatchRequestError::Plan { index, error })?;

            if let Some(&first) = identities.get(plan.identity()) {
                return Err(TestBatchRequestError::DuplicateIdentity { index, first });
            }

            identities.insert(plan.identity(), index);

            // Validated plans bound each text, so the sum cannot overflow.
            text_bytes += plan.identity.len() + plan.filters.iter().map(String::len).sum::<usize>();
        }

        if text_bytes > MAXIMUM_TEST_BATCH_TEXT_BYTES {
            return Err(TestBatchRequestError::TextTooLong {
                length: text_bytes,
                maximum: MAXIMUM_TEST_BATCH_TEXT_BYTES,
            });
        }

        Ok(())
    }

    /// Returns plans in execution order.
    pub fn plans(&self) -> &[TestBatchPlan] {
        &self.plans
    }
}

/// The exact protocol limit that a test batch request violates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TestBatchRequestError {
    /// The batch has no plans.
    NoPlans,
    /// The batch has more plans than the protocol allows.
    TooManyPlans {
        count: usize,
        maximum: usize,
    },
    /// The plan at this index violates a plan limit.
    Plan {
        index: usize,
        error: TestBatchPlanError,
    },
    /// The plan at this index repeats the identity of an earlier plan.
    DuplicateIdentity {
        index: usize,
        first: usize,
    },
    /// The identities and filters of all plans together are longer than the protocol allows.
    TextTooLong {
        length: usize,
        maximum: usize,
    },
}

#[cfg(test)]
mod tests {
    use super::{
        MAXIMUM_TEST_BATCH_FILTER_BYTES, MAXIMUM_TEST_BATCH_PLAN_FILTERS, MAXIMUM_TEST_BATCH_PLAN_IDENTITY_BYTES,
        TestBatchPlan, TestBatchPlanError, TestBatchRequest, TestBatchRequestError,
    };

    #[test]
    fn batch_requests_require_valid_unique_ordered_plans() {
        let first = TestBatchPlan::try_new("sequential", [], 1, Some(1000))
            .unwrap_or_else(|error| panic!("first plan must be valid: {error:?}"));

        let second = TestBatchPlan::try_new("parallel", ["memory".to_owned()], 2, None)
            .unwrap_or_else(|error| panic!("second plan must be valid: {error:?}"));

        let batch = TestBatchRequest::try_new([first.clone(), second.clone()])
            .unwrap_or_else(|error| panic!("batch must be valid: {error:?}"));

        assert_eq!(batch.plans(), [first.clone(), second]);

        assert_eq!(
            TestBatchRequest::try_new([first.clone(), first]),
            Err(TestBatchRequestError::DuplicateIdentity { index: 1, first: 0 })
        );

        assert_eq!(TestBatchRequest::try_new([]), Err(TestBatchRequestError::NoPlans));
    }

    #[test]
    fn plan_construction_rejects_oversized_identity_filters_and_filter_text() {
        assert_eq!(
            TestBatchPlan::try_new("a".repeat(MAXIMUM_TEST_BATCH_PLAN_IDENTITY_BYTES + 1), [], 1, None,),
            Err(TestBatchPlanError::IdentityTooLong {
                length: MAXIMUM_TEST_BATCH_PLAN_IDENTITY_BYTES + 1,
                maximum: MAXIMUM_TEST_BATCH_PLAN_IDENTITY_BYTES,
            })
        );

        assert_eq!(
            TestBatchPlan::try_new("Upper", [], 1, None),
            Err(TestBatchPlanError::IdentityCharacter { offset: 0 })
        );

        assert_eq!(TestBatchPlan::try_new("", [], 1, None), Err(TestBatchPlanError::EmptyIdentity));

        assert_eq!(
            TestBatchPlan::try_new("workers", [], 0, None),
            Err(TestBatchPlanError::NoWorkers)
        );

        assert_eq!(
            TestBatchPlan::try_new("empty-filter", ["x".to_owned(), String::new()], 1, None),
            Err(TestBatchPlanError::EmptyFilter { filter: 1 })
        );

        assert_eq!(
            TestBatchPlan::try_new(
                "filters",
                (0..=MAXIMUM_TEST_BATCH_PLAN_FILTERS).map(|index| index.to_string()),
                1,
                None,
            ),
            Err(TestBatchPlanError::TooManyFilters {
                count: MAXIMUM_TEST_BATCH_PLAN_FILTERS + 1,
                maximum: MAXIMUM_TEST_BATCH_PLAN_FILTERS,
            })
        );

        assert_eq!(
            TestBatchPlan::try_new("filter-text", ["x".repeat(MAXIMUM_TEST_BATCH_FILTER_BYTES + 1)], 1, None,),
            Err(TestBatchPlanError::FilterTooLong {
                filter: 0,
                length: MAXIMUM_TEST_BATCH_FILTER_BYTES + 1,
                maximum: MAXIMUM_TEST_BATCH_FILTER_BYTES,
            })
        );
    }

    #[test]
    fn batch_construction_rejects_oversized_aggregate_text() {
        let plans = (0..64).map(|index| {
            TestBatchPlan::try_new(
                format!("plan-{index}"),
                (0..MAXIMUM_TEST_BATCH_PLAN_FILTERS).map(|_| "x".repeat(MAXIMUM_TEST_BATCH_FILTER_BYTES)),
                1,
                None,
            )
            .unwrap_or_else(|error| panic!("individual plan must be bounded: {error:?}"))
        });

        assert!(matches!(
            TestBatchRequest::try_new(plans),
            Err(TestBatchRequestError::TextTooLong { maximum: 65_536, .. })
        ));
    }
}
