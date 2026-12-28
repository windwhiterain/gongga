use super::{Model, Price};

/// A row with nothing stated but its id, the way a `[[serving]]` starts.
fn bare(id: &str) -> Model {
    Model {
        id: id.to_string(),
        model_id: None,
        name: id.to_string(),
        context: None,
        unmasked_context: None,
        endpoints: Vec::new(),
        max_output_tokens: None,
        reasoning_levels: Vec::new(),
        reasoning_default: None,
        reasoning_mapping: Default::default(),
        modalities: None,
        builtin_tools: Vec::new(),
        price: None,
        tier: None,
        defaults: Default::default(),
    }
}

/// What a relay's own catalogue says about one model it sells.
fn discovered(id: &str) -> Model {
    Model {
        name: format!("{id} (relay)"),
        context: Some(262_144),
        endpoints: vec!["openai".to_string()],
        max_output_tokens: Some(32_768),
        reasoning_levels: vec!["low".to_string(), "high".to_string()],
        reasoning_default: Some("high".to_string()),
        modalities: Some(Vec::new()),
        price: Some(Price {
            input: 0.3,
            cache_read: 0.03,
            output: 1.2,
        }),
        tier: Some("pro".to_string()),
        ..bare(id)
    }
}

#[test]
fn a_stated_fact_survives_what_a_route_claims() {
    let mut shared = bare("qwen3.8-max");
    shared.name = "Qwen 3.8 Max".to_string();
    shared.context = Some(1_000_000);
    shared.modalities = Some(vec!["image".to_string()]);

    assert!(shared.fill_gaps_from(&discovered("qwen3.8-max")));

    // The roster's words, not the relay's: it sells the same model, not a smaller one.
    assert_eq!(shared.name, "Qwen 3.8 Max");
    assert_eq!(shared.context, Some(1_000_000));
    assert_eq!(shared.modalities, Some(vec!["image".to_string()]));
    // What only the relay knew arrives, and it is the reason the row is shared at all.
    assert_eq!(shared.price.unwrap().output, 1.2);
    assert_eq!(shared.max_output_tokens, Some(32_768));
    assert_eq!(shared.reasoning_levels, vec!["low", "high"]);
}

#[test]
fn a_row_that_states_nothing_takes_everything() {
    let mut empty = bare("glm-5.3");
    assert!(empty.fill_gaps_from(&discovered("glm-5.3")));
    assert_eq!(empty.name, "glm-5.3 (relay)");
    assert_eq!(empty.context, Some(262_144));
    assert_eq!(empty.tier.as_deref(), Some("pro"));
}

#[test]
fn an_explicit_empty_modality_list_stays_text_only() {
    let mut text_only = bare("deepseek-v4-pro");
    text_only.modalities = Some(Vec::new());

    text_only.fill_gaps_from(&discovered("deepseek-v4-pro"));

    assert_eq!(text_only.modalities, Some(Vec::new()));
    assert!(!crate::config::accepts_modality(
        text_only.modalities.as_deref(),
        crate::multimodal::Modality::Image,
    ));
    assert!(crate::config::accepts_modality(
        None::<&[String]>,
        crate::multimodal::Modality::Audio
    ));
}

#[test]
fn a_row_with_nothing_to_gain_says_so() {
    let settled = discovered("deepseek-v4-pro");
    let mut copy = settled.clone();
    // Everything is stated, so the roster reads the same: no republish.
    assert!(!copy.fill_gaps_from(&settled));
    assert_eq!(copy.context, settled.context);
}

#[test]
fn a_free_row_states_a_price_and_the_plan_reads_it_at_an_equivalent_ratio() {
    let free = Price {
        input: 0.0,
        cache_read: 0.0,
        output: 0.0,
    };
    // Zero is what a relay charges, not a missing answer: the row stated a price.
    assert!(free.stated());
    let rates = crate::prefix_cache::Rates {
        price: free,
        invalid: 0.0,
        ttl_ms: 0,
    };
    // `0 < 0` would be false, which is why the plan reads a double zero at `Price::FREE`.
    assert!(rates.worth_planning());
    // 100 cached tokens at the equivalent 0.1, nothing fresh: the ratio, not a bill.
    assert!((rates.cost(100, 0) - 10.0).abs() < 1e-9);
}

#[test]
fn a_paid_row_is_planned_at_the_numbers_the_roster_stated() {
    let paid = Price {
        input: 0.3,
        cache_read: 0.03,
        output: 1.2,
    };
    let rates = crate::prefix_cache::Rates {
        price: paid,
        invalid: 0.0,
        ttl_ms: 0,
    };
    assert!(rates.worth_planning());
    assert!((rates.cost(100, 0) - 3.0).abs() < 1e-9);
    // A partial zero is still a price: only an unstated row is refused.
    let partial = Price {
        input: 0.2,
        cache_read: 0.0,
        output: 0.5,
    };
    assert!(partial.stated());
}

#[test]
fn a_serving_that_charges_nothing_is_still_a_model_a_session_can_name() {
    // The roster's built-in default shape: one local route, one model, and three-zero pricing because nothing is charged.
    let roster = r#"
[[model]]
id = "minicpm5-2b"
name = "MiniCPM5 2B"
context = 32768
max_output = 4096

[[route]]
id = "gongga-official"
name = "Gongga official"

[[route.endpoint]]
id = "openai"
api = "openai-responses"
base_url = "http://127.0.0.1:8311/v1"

[[serving]]
route = "gongga-official"
model = "minicpm5-2b"

[serving.price]
currency = "CNY"
unit = "per_1m_tokens"
input = 0
output = 0
cache_read = 0
"#;
    let path = std::env::temp_dir().join(format!("gongga-free-roster-{}.toml", std::process::id()));
    std::fs::write(&path, roster).expect("the fixture is written");
    let catalog = super::Catalog::load_file(&path);
    let _ = std::fs::remove_file(&path);

    assert!(
        catalog.problem().is_none(),
        "the roster is read: {:?}",
        catalog.problem()
    );
    // Naming it works: a zero price is a price, not a missing answer.
    let entry = catalog
        .entry("gongga-official/minicpm5-2b")
        .expect("a free serving resolves");
    assert_eq!(
        entry.price,
        Price {
            input: 0.0,
            cache_read: 0.0,
            output: 0.0
        }
    );
    // And it can be the model a session that names none lands on.
    let default = catalog.default_entry().expect("a default is found");
    assert_eq!(default.model, "gongga-official/minicpm5-2b");
}

#[test]
fn a_negative_rate_is_refused_and_zero_is_not() {
    assert!(
        Price {
            input: 0.0,
            cache_read: 0.0,
            output: 0.0
        }
        .stated()
    );
    assert!(
        Price {
            input: 2.0,
            cache_read: 0.0,
            output: 8.0
        }
        .stated()
    );
    assert!(
        !Price {
            input: -0.01,
            cache_read: 0.0,
            output: 8.0
        }
        .stated()
    );
    assert!(
        !Price {
            input: 2.0,
            cache_read: f64::NAN,
            output: 8.0
        }
        .stated()
    );
}
