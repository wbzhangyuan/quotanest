//! [`MemoryStore`] 的用例：五张表的读写语义。
//!
//! 27 条与 `SqliteStore` 共享的语义都收在 [`store_contract`]，这里只剩一行包装；
//! 真实的 `SqliteStore` 必须给出同样的答案。

use quotanest_core::testing::{MemoryStore, store_contract};

// ---------------------------------------------------------- MemoryStore 读取偏移

#[test]
fn offset_is_none_before_anything_is_saved() {
    store_contract::offset_is_none_before_anything_is_saved(&MemoryStore::new());
}

#[test]
fn save_offset_then_read_back_unchanged() {
    store_contract::save_offset_then_read_back_unchanged(&MemoryStore::new());
}

#[test]
fn saving_again_overwrites_the_previous_offset() {
    store_contract::saving_again_overwrites_the_previous_offset(&MemoryStore::new());
}

// ---------------------------------------------------------- MemoryStore 额度采样

#[test]
fn samples_filter_by_window_and_since_sorted_by_observed_at() {
    store_contract::samples_filter_by_window_and_since_sorted_by_observed_at(&MemoryStore::new());
}

#[test]
fn since_is_an_inclusive_lower_bound_for_samples() {
    store_contract::since_is_an_inclusive_lower_bound_for_samples(&MemoryStore::new());
}

// -------------------------------------------------------- MemoryStore 已宣布事件

#[test]
fn announced_starts_empty() {
    store_contract::announced_starts_empty(&MemoryStore::new());
}

#[test]
fn mark_announced_adds_keys() {
    store_contract::mark_announced_adds_keys(&MemoryStore::new());
}

#[test]
fn prune_announced_drops_keys_outside_keep() {
    store_contract::prune_announced_drops_keys_outside_keep(&MemoryStore::new());
}

// -------------------------------------------------------- MemoryStore 保留的报告

#[test]
fn retained_report_is_none_before_retain() {
    store_contract::retained_report_is_none_before_retain(&MemoryStore::new());
}

#[test]
fn retain_then_read_back_unchanged() {
    store_contract::retain_then_read_back_unchanged(&MemoryStore::new());
}

#[test]
fn retain_replaces_the_previous_report() {
    store_contract::retain_replaces_the_previous_report(&MemoryStore::new());
}

// ------------------------------------------------------- MemoryStore token 账本

#[test]
fn ledger_starts_empty() {
    store_contract::ledger_starts_empty(&MemoryStore::new());
}

#[test]
fn feeding_the_same_batch_twice_leaves_the_buckets_unchanged() {
    store_contract::feeding_the_same_batch_twice_leaves_the_buckets_unchanged(&MemoryStore::new());
}

#[test]
fn a_changed_value_on_the_same_key_moves_the_bucket_by_the_exact_delta() {
    store_contract::a_changed_value_on_the_same_key_moves_the_bucket_by_the_exact_delta(
        &MemoryStore::new(),
    );
}

#[test]
fn moving_an_event_to_another_period_debits_the_old_bucket_and_credits_the_new() {
    store_contract::moving_an_event_to_another_period_debits_the_old_bucket_and_credits_the_new(
        &MemoryStore::new(),
    );
}

#[test]
fn forget_source_zeroes_that_sources_contribution_only() {
    let store = MemoryStore::new();
    store_contract::forget_source_zeroes_that_sources_contribution_only(&store, || {
        store.usage_events()
    });
}

#[test]
fn the_same_key_from_two_sources_is_one_event_until_both_are_forgotten() {
    let store = MemoryStore::new();
    store_contract::the_same_key_from_two_sources_is_one_event_until_both_are_forgotten(
        &store,
        || store.usage_events(),
    );
}

#[test]
fn a_different_value_from_a_second_source_overwrites_but_keeps_the_first_source() {
    let store = MemoryStore::new();
    store_contract::a_different_value_from_a_second_source_overwrites_but_keeps_the_first_source(
        &store,
        || store.usage_events(),
    );
}

#[test]
fn a_larger_total_from_a_second_source_replaces_the_event() {
    let store = MemoryStore::new();
    store_contract::a_larger_total_from_a_second_source_replaces_the_event(&store, || {
        store.usage_events()
    });
}

#[test]
fn a_smaller_total_from_a_later_copy_leaves_the_event_and_buckets_alone() {
    let store = MemoryStore::new();
    store_contract::a_smaller_total_from_a_later_copy_leaves_the_event_and_buckets_alone(
        &store,
        || store.usage_events(),
    );
}

#[test]
fn a_copy_differing_only_in_session_id_keeps_the_first_session_id() {
    let store = MemoryStore::new();
    store_contract::a_copy_differing_only_in_session_id_keeps_the_first_session_id(&store, || {
        store.usage_events()
    });
}

#[test]
fn a_missing_session_id_is_filled_by_a_later_copy() {
    let store = MemoryStore::new();
    store_contract::a_missing_session_id_is_filled_by_a_later_copy(&store, || store.usage_events());
}

#[test]
fn offset_keys_need_the_path_to_stay_apart() {
    let store = MemoryStore::new();
    store_contract::offset_keys_need_the_path_to_stay_apart(&store, || store.usage_events());
}

#[test]
fn re_reading_a_forgotten_source_restores_the_exact_contribution() {
    store_contract::re_reading_a_forgotten_source_restores_the_exact_contribution(
        &MemoryStore::new(),
    );
}

#[test]
fn buckets_always_equal_the_sum_of_their_events_under_random_traffic() {
    let store = MemoryStore::new();
    store_contract::buckets_always_equal_the_sum_of_their_events_under_random_traffic(
        &store,
        || store.usage_events(),
    );
}

#[test]
fn the_same_model_name_under_two_vendors_lands_in_different_buckets() {
    store_contract::the_same_model_name_under_two_vendors_lands_in_different_buckets(
        &MemoryStore::new(),
    );
}

#[test]
fn token_buckets_since_is_an_inclusive_lower_bound() {
    store_contract::token_buckets_since_is_an_inclusive_lower_bound(&MemoryStore::new());
}

#[test]
fn token_buckets_are_ordered_by_start_then_vendor_then_model() {
    store_contract::token_buckets_are_ordered_by_start_then_vendor_then_model(&MemoryStore::new());
}

#[test]
fn events_written_in_another_time_zone_land_in_the_same_utc_bucket() {
    store_contract::events_written_in_another_time_zone_land_in_the_same_utc_bucket(
        &MemoryStore::new(),
    );
}

#[test]
fn token_buckets_between_has_exclusive_upper_bound() {
    store_contract::token_buckets_between_has_exclusive_upper_bound(&MemoryStore::new());
}
