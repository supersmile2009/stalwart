/*
 * SPDX-FileCopyrightText: 2020 Stalwart Labs LLC <hello@stalw.art>
 *
 * SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-SEL
 */

use crate::core::Session;
use common::{config::mailstore::spamfilter::SpamFilterAction, network::SessionStream};
use mail_auth::{ArcOutput, DkimOutput, DmarcResult, dkim2::Dkim2Output, dmarc::Policy};
use mail_parser::Message;
use spam_filter::{
    MessageTexts, SpamFilterInput,
    analysis::{
        init::SpamFilterInit,
        score::{SpamFilterAnalyzeScore, SpamFilterScore},
    },
};

impl<T: SessionStream> Session<T> {
    pub async fn spam_classify<'x>(
        &'x self,
        message: &'x Message<'x>,
        dkim_result: &'x [DkimOutput<'x>],
        dkim2_result: Option<&'x Dkim2Output<'x>>,
        arc_result: Option<&'x ArcOutput<'x>>,
        dmarc_result: Option<&'x DmarcResult>,
        dmarc_policy: Option<&'x Policy>,
    ) -> SpamFilterAction<SpamFilterScore> {
        let server = &self.server;
        let texts = MessageTexts::new(message, server.core.spam.text_limits);
        let mut ctx = server.spam_filter_init(self.build_spam_input(
            message,
            &texts,
            dkim_result,
            dkim2_result,
            arc_result,
            dmarc_result,
            dmarc_policy,
        ));

        if !self.is_authenticated() {
            // Spam classification
            server.spam_filter_classify(&mut ctx).await
        } else {
            // Do not classify authenticated sessions
            SpamFilterAction::Disabled
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_spam_input<'x>(
        &'x self,
        message: &'x Message<'x>,
        texts: &'x MessageTexts<'x>,
        dkim_result: &'x [DkimOutput<'x>],
        dkim2_result: Option<&'x Dkim2Output<'x>>,
        arc_result: Option<&'x ArcOutput>,
        dmarc_result: Option<&'x DmarcResult>,
        dmarc_policy: Option<&'x Policy>,
    ) -> SpamFilterInput<'x> {
        SpamFilterInput {
            message,
            texts,
            span_id: self.data.session_id,
            arc_result,
            spf_ehlo_result: self.origin_spf_ehlo(),
            spf_mail_from_result: self.origin_spf_mail_from(),
            dkim_result,
            dkim2_result,
            dmarc_result,
            dmarc_policy,
            iprev_result: self.origin_iprev(),
            remote_ip: self.origin_ip(),
            ehlo_domain: self.origin_helo().into(),
            authenticated_as: self.data.authenticated_as.as_ref().map(|a| a.name()),
            asn: self.origin_asn_geo().asn.as_ref().map(|a| a.id),
            country: self.origin_asn_geo().country.as_deref(),
            is_tls: self.stream.is_tls(),
            env_from: self
                .data
                .mail_from
                .as_ref()
                .map(|m| m.address_lcase.as_str())
                .unwrap_or_default(),
            env_from_flags: self
                .data
                .mail_from
                .as_ref()
                .map(|m| m.flags)
                .unwrap_or_default(),
            env_rcpt_rewritten_to: self
                .data
                .rcpt_to
                .iter()
                .map(|r| r.address_lcase.as_str())
                .collect(),
            env_rcpt_orig_to: self.data.rcpt_to.iter().map(|r| r.orig_address()).collect(),
            is_test: false,
            is_train: false,
        }
    }
}
