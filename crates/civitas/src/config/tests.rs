//! Tests of the run configuration.

use super::*;

#[test]
fn a_price_is_four_rates_and_prices_a_usage() {
    let p = Price::parse("2.50, 10, 0.25, 2.50").expect("four rates");
    assert_eq!(
        p,
        Price {
            input: 2.5,
            output: 10.0,
            cache_read: 0.25,
            cache_write: 2.5,
            model: String::new(),
            service_tier: None
        }
    );
    let u = crate::event::Usage {
        calls: 1,
        input_tokens: 1_000_000,
        output_tokens: 100_000,
        cache_read_input_tokens: 4_000_000,
        cache_creation_input_tokens: 0,
        largest_call_input_tokens: 5_000_000,
    };
    assert!((p.cost(&u) - 4.5).abs() < 1e-9);
    assert!(Price::parse("2.5,10,0.25").is_err());
    assert!(Price::parse("2.5,ten,0.25,2.5").is_err());
    assert!(Price::parse("2.5,10,-1,2.5").is_err());
}

#[test]
fn a_cap_without_a_price_is_refused() {
    let mut cfg = RunConfig::default();
    cfg.model.model = "m".into();
    cfg.cap_dollars = 50.0;
    assert!(cfg.check().is_err());
    cfg.model.price = Some(Price::parse("1,1,1,1").unwrap().for_run(&cfg.model));
    assert!(cfg.check().is_ok());
    cfg.cap_dollars = -1.0;
    assert!(cfg.check().is_err());
}

#[test]
fn the_responses_dialect_keeps_the_fields_it_writes() {
    let mut cfg = RunConfig::default();
    cfg.model.model = "m".into();
    cfg.model.backend = Backend::OpenAiResponses;
    cfg.model
        .extra_body
        .insert("reasoning".into(), serde_json::json!({ "effort": "low" }));
    assert!(cfg.check().is_ok());
    for its_own in ["input", "instructions", "max_output_tokens", "store", "stream"] {
        let mut c = cfg.clone();
        c.model.extra_body.insert(its_own.into(), serde_json::json!(1));
        assert!(c.check().is_err(), "{its_own} is written by the dialect");
    }
    // The other dialect's bound is its own business here.
    cfg.model
        .extra_body
        .insert(cfg.model.max_tokens_field.clone(), serde_json::json!(1));
    assert!(cfg.check().is_ok());
    cfg.model.base_url = String::new();
    assert!(cfg.check().is_err());
    let named: Backend = serde_json::from_str("\"openai_responses\"").unwrap();
    assert_eq!(named, Backend::OpenAiResponses);
}
