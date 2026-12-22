//! The person's ChatGPT plan: the sign-in to it and its models.
//!
//! OpenAI lets apps that run on the person's own computer use the plan the person has ("Sign in
//! with ChatGPT"). The person allows it in their browser; this Mac then holds tokens that let its
//! requests in, and renews them as they run out.

mod account;
mod aside;
mod identity;
#[cfg(test)]
mod pretended;
mod service;
mod sign_in;
mod site;
mod translation;

#[cfg(test)]
pub(crate) use account::tests::signed_in;
pub use account::{Account, AccountError, PlanModel};
pub use aside::Asides;
pub(crate) use service::Service;
#[cfg(test)]
pub(crate) use service::tests::{Answer, pretend};
pub use sign_in::SignInError;

/// Where the person sees how much of their plan is used, and sets how much of it this app may.
pub const USAGE_PAGE: &str = "https://chatgpt.com/settings/usage";
