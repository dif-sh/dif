//! dif-stats for JavaScript. Objects cross as JSON text.
//! `tests/vectors` of dif-stats shows each shape.

mod json;

pub use json::{analyze, assess, metric, srm};

use wasm_bindgen::prelude::*;

fn js(result: Result<String, String>) -> Result<String, JsError> {
    result.map_err(|e| JsError::new(&e))
}

#[wasm_bindgen(js_name = analyze)]
pub fn analyze_js(input: &str) -> Result<String, JsError> {
    js(analyze(input))
}

#[wasm_bindgen(js_name = assess)]
pub fn assess_js(input: &str) -> Result<String, JsError> {
    js(assess(input))
}

#[wasm_bindgen(js_name = metric)]
pub fn metric_js(input: &str) -> Result<String, JsError> {
    js(metric(input))
}

#[wasm_bindgen(js_name = srm)]
pub fn srm_js(input: &str) -> Result<String, JsError> {
    js(srm(input))
}

#[wasm_bindgen]
pub fn erfc(x: f64) -> f64 {
    dif_stats::erfc(x)
}

#[wasm_bindgen(js_name = chi2Sf)]
pub fn chi2_sf(x: f64, df: i32) -> f64 {
    dif_stats::chi2_sf(x, df.into())
}

#[wasm_bindgen(js_name = normalInverseCdf)]
pub fn normal_inverse_cdf(p: f64) -> f64 {
    dif_stats::normal_inverse_cdf(p)
}

#[wasm_bindgen(js_name = requiredSamplePerArm)]
pub fn required_sample_per_arm(p0: f64, mde_rel: f64, alpha: f64, power: f64) -> Option<f64> {
    dif_stats::required_sample_per_arm(p0, mde_rel, alpha, power).map(|n| n as f64)
}

#[wasm_bindgen(js_name = requiredSamplePerArmMean)]
pub fn required_sample_per_arm_mean(
    mean: f64,
    variance: f64,
    mde_rel: f64,
    alpha: f64,
    power: f64,
) -> Option<f64> {
    dif_stats::required_sample_per_arm_mean(mean, variance, mde_rel, alpha, power).map(|n| n as f64)
}
