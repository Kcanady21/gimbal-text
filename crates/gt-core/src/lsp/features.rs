// SPDX-License-Identifier: GPL-3.0-or-later
//! What the server said it can do, reduced to the facts M3b needs.
//!
//! The client stores this once per process at `Ready` time and hands it to the
//! UI, so a completion popup only opens for a server that has a completion
//! provider and only listens for the trigger characters the server named.

use lsp_types::{HoverProviderCapability, ServerCapabilities};

/// The M3b-relevant part of a server's capabilities.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerFeatures {
    /// `completionProvider` is present.
    pub completion: bool,
    /// `completionProvider.resolveProvider` is true.
    pub completion_resolve: bool,
    /// `completionProvider.triggerCharacters`, in the server's order.
    pub completion_triggers: Vec<String>,
    /// `hoverProvider` is true or an options object.
    pub hover: bool,
    /// `signatureHelpProvider` is present.
    pub signature_help: bool,
    /// `signatureHelpProvider.triggerCharacters`.
    pub signature_triggers: Vec<String>,
    /// `signatureHelpProvider.retriggerCharacters`.
    pub signature_retriggers: Vec<String>,
}

impl ServerFeatures {
    pub fn from_capabilities(capabilities: &ServerCapabilities) -> Self {
        let completion = capabilities.completion_provider.as_ref();
        let signature = capabilities.signature_help_provider.as_ref();
        let hover = match &capabilities.hover_provider {
            Some(HoverProviderCapability::Simple(enabled)) => *enabled,
            Some(HoverProviderCapability::Options(_)) => true,
            None => false,
        };
        Self {
            completion: completion.is_some(),
            completion_resolve: completion
                .and_then(|options| options.resolve_provider)
                .unwrap_or(false),
            completion_triggers: completion
                .and_then(|options| options.trigger_characters.clone())
                .unwrap_or_default(),
            hover,
            signature_help: signature.is_some(),
            signature_triggers: signature
                .and_then(|options| options.trigger_characters.clone())
                .unwrap_or_default(),
            signature_retriggers: signature
                .and_then(|options| options.retrigger_characters.clone())
                .unwrap_or_default(),
        }
    }

    /// A single character the server named as a completion trigger.
    pub fn is_completion_trigger(&self, ch: char) -> bool {
        self.completion_triggers
            .iter()
            .any(|trigger| trigger == ch.to_string().as_str())
    }

    /// A single character the server named as a signature trigger or
    /// retrigger.
    pub fn is_signature_trigger(&self, ch: char) -> bool {
        let text = ch.to_string();
        self.signature_triggers
            .iter()
            .any(|trigger| trigger == &text)
            || self
                .signature_retriggers
                .iter()
                .any(|trigger| trigger == &text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::{
        CompletionOptions, HoverOptions, SignatureHelpOptions, WorkDoneProgressOptions,
    };

    #[test]
    fn a_server_with_nothing_advertises_nothing() {
        let features = ServerFeatures::from_capabilities(&ServerCapabilities::default());
        assert_eq!(features, ServerFeatures::default());
        assert!(!features.completion);
        assert!(!features.hover);
        assert!(!features.signature_help);
    }

    #[test]
    fn the_trigger_characters_and_resolve_flag_survive() {
        let capabilities = ServerCapabilities {
            completion_provider: Some(CompletionOptions {
                resolve_provider: Some(true),
                trigger_characters: Some(vec![".".to_string(), ":".to_string()]),
                ..CompletionOptions::default()
            }),
            hover_provider: Some(HoverProviderCapability::Options(HoverOptions {
                work_done_progress_options: WorkDoneProgressOptions::default(),
            })),
            signature_help_provider: Some(SignatureHelpOptions {
                trigger_characters: Some(vec!["(".to_string(), ",".to_string()]),
                retrigger_characters: Some(vec![")".to_string()]),
                work_done_progress_options: WorkDoneProgressOptions::default(),
            }),
            ..ServerCapabilities::default()
        };
        let features = ServerFeatures::from_capabilities(&capabilities);
        assert!(features.completion);
        assert!(features.completion_resolve);
        assert_eq!(features.completion_triggers, [".", ":"]);
        assert!(features.hover);
        assert!(features.signature_help);
        assert_eq!(features.signature_triggers, ["(", ","]);
        assert_eq!(features.signature_retriggers, [")"]);
        assert!(features.is_completion_trigger('.'));
        assert!(!features.is_completion_trigger('x'));
        assert!(features.is_signature_trigger(')'));
    }
}
