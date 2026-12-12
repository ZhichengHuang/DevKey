// Rust port of ShipKey 5f0f7d6 packages/core/src/providers/registry.ts.
// MIT, Copyright (c) 2026 chekusu, Inc. See the repository LICENSE.
// Preserve first-match order and distinguish prefix tests from substrings.
use zeroize::Zeroizing;
const PROVIDERS: &[(&str, &[&str])] = &[
    ("OpenRouter", &["OPENROUTER"]),
    ("OpenAI", &["OPENAI"]),
    ("Anthropic", &["ANTHROPIC", "CLAUDE_API"]),
    ("Google AI", &["GEMINI", "GOOGLE_AI", "GOOGLE_GENERATIVE"]),
    ("Replicate", &["REPLICATE"]),
    ("Hugging Face", &["HUGGINGFACE", "HUGGING_FACE", "^HF_"]),
    ("fal.ai", &["FAL"]),
    ("xAI", &["XAI", "GROK"]),
    ("Stripe", &["STRIPE"]),
    ("GitHub OAuth", &["GITHUB"]),
    ("Reddit", &["REDDIT"]),
    ("Product Hunt", &["PRODUCTHUNT", "PRODUCT_HUNT", "^PH_"]),
    ("Discord", &["DISCORD"]),
    ("Slack", &["SLACK"]),
    ("Google", &["GOOGLE", "^GCP_", "^GCLOUD_"]),
    ("Clerk", &["CLERK"]),
    ("Auth0", &["AUTH0"]),
    ("Agora", &["AGORA"]),
    ("Twilio", &["TWILIO"]),
    ("SendGrid", &["SENDGRID"]),
    ("Resend", &["RESEND"]),
    ("Supabase", &["SUPABASE"]),
    ("Turso", &["TURSO"]),
    ("Upstash", &["UPSTASH"]),
    ("Neon", &["NEON"]),
    ("Database", &["DATABASE", "^DB_"]),
    ("Redis", &["REDIS"]),
    ("Expo", &["EXPO"]),
    ("Daytona", &["DAYTONA"]),
    ("Mapbox", &["MAPBOX"]),
    ("OpenWeather", &["OPENWEATHER"]),
    ("Coinbase", &["COINBASE"]),
    ("Alchemy", &["ALCHEMY"]),
    ("WalletConnect", &["WALLETCONNECT", "WALLET_CONNECT"]),
    ("Pimlico", &["PIMLICO"]),
    ("Etherscan", &["ETHERSCAN"]),
    ("TinaCMS", &["TINA"]),
    ("Notion", &["NOTION"]),
    ("Plausible", &["PLAUSIBLE"]),
    ("Formspree", &["FORMSPREE"]),
    ("Turnstile", &["TURNSTILE"]),
    ("Cloudflare", &["CLOUDFLARE", "^R2_"]),
    ("npm", &["^NPM"]),
    ("AWS", &["^AWS", "^EC2_"]),
    ("Vercel", &["VERCEL"]),
    ("Fly", &["FLY"]),
    ("Sentry", &["SENTRY"]),
    ("ClickHouse", &["CLICKHOUSE"]),
    ("Sandbank", &["SANDBANK", "SANDBOX"]),
    ("Session", &["SESSION"]),
];

pub(super) fn guess(name: &str) -> &'static str {
    let upper = Zeroizing::new(name.to_ascii_uppercase());
    for (label, rules) in PROVIDERS {
        if rules.iter().any(|rule| match rule.strip_prefix('^') {
            Some(prefix) => upper.starts_with(prefix),
            None => upper.contains(rule),
        }) {
            return label;
        }
    }
    "General"
}

#[test]
fn matches_in_upstream_order() {
    assert_eq!(PROVIDERS.len(), 50);
    for (label, rules) in PROVIDERS {
        for pattern in *rules {
            assert_eq!(
                guess(&pattern.trim_start_matches('^').to_ascii_lowercase()),
                *label
            );
        }
    }
    assert_eq!(guess("GOOGLE_GENERATIVE_KEY"), "Google AI");
    assert_eq!(guess("OTHER_HF_TOKEN"), "General");
    assert_eq!(guess("internal_AWS_ID"), "General");
    assert_eq!(guess("OPENAI_DATABASE"), "OpenAI");
}
