/*
 * SPDX-FileCopyrightText: 2026 supersmile2009
 *
 * SPDX-License-Identifier: AGPL-3.0-only
 */

//! Trusted relays (fork-only).
//!
//! A backup MX that relays to this server hides the real sender: every message arrives from the backup's
//! address, so SPF, reverse DNS, DNSBL and ASN checks would judge the backup instead of the sender. For a
//! connection from an address listed in `STALWART_TRUSTED_RELAYS` (comma-separated IPs), the sender's
//! address and HELO name are taken from the newest `Received:` header, which the relay wrote when it
//! accepted the message, and SPF, reverse DNS and the ASN lookup are run again for them. Authentication
//! results, DMARC, `Received-SPF` and the spam filter then use the original sender; this server's own
//! `Received:` header still records the relay. Only list relays you control: their `Received:` header is
//! taken at face value.

use crate::core::Session;
use common::network::{SessionStream, asn::AsnGeoLookupResult};
use mail_auth::{IprevOutput, SpfOutput, spf::verify::SpfParameters};
use mail_parser::{Host, Message};
use std::{net::IpAddr, sync::OnceLock};

pub struct RelayedOrigin {
    pub remote_ip: IpAddr,
    pub helo_domain: String,
    pub iprev: IprevOutput,
    pub spf_ehlo: SpfOutput,
    pub spf_mail_from: SpfOutput,
    pub asn_geo_data: AsnGeoLookupResult,
}

pub fn trusted_relays() -> &'static [IpAddr] {
    static RELAYS: OnceLock<Vec<IpAddr>> = OnceLock::new();
    RELAYS.get_or_init(|| {
        std::env::var("STALWART_TRUSTED_RELAYS")
            .map(|value| {
                value
                    .split([',', ' '])
                    .filter_map(|ip| ip.trim().parse().ok())
                    .collect()
            })
            .unwrap_or_default()
    })
}

impl<T: SessionStream> Session<T> {
    /// The original sender of a message handed over by a trusted relay, if this connection is one.
    pub async fn relayed_origin(&self, message: &Message<'_>) -> Option<Box<RelayedOrigin>> {
        let relays = trusted_relays();
        if relays.is_empty() || !relays.contains(&self.data.remote_ip) {
            return None;
        }

        // The newest Received header is the relay's record of the connection it accepted.
        let received = message.all_received().next()?;
        let remote_ip = received.from_ip()?;
        if relays.contains(&remote_ip) {
            return None;
        }
        let helo_domain = match received.helo().or_else(|| received.from()) {
            Some(Host::Name(name)) => name.to_lowercase(),
            Some(Host::IpAddr(ip)) => format!("[{ip}]"),
            None => String::new(),
        };

        let dns = &self.server.core.smtp.resolvers.dns;
        let cache = &self.server.inner.cache;
        let spf_ehlo = dns
            .verify_spf(cache.build_auth_parameters(SpfParameters::helo(
                remote_ip,
                &helo_domain,
                &self.hostname,
            )))
            .await;
        let iprev = dns
            .verify_iprev(cache.build_auth_parameters(remote_ip))
            .await;
        let spf_mail_from = match self.data.mail_from.as_ref().filter(|m| !m.address.is_empty()) {
            Some(mail_from) => {
                dns.check_host(cache.build_auth_parameters(SpfParameters::new(
                    remote_ip,
                    &mail_from.domain,
                    &helo_domain,
                    &self.hostname,
                    &mail_from.address_lcase,
                )))
                .await
            }
            None => {
                let postmaster = format!("postmaster@{helo_domain}");
                dns.check_host(cache.build_auth_parameters(SpfParameters::new(
                    remote_ip,
                    &helo_domain,
                    &helo_domain,
                    &self.hostname,
                    &postmaster,
                )))
                .await
            }
        };
        let asn_geo_data = self.server.lookup_asn_country(remote_ip).await;

        Some(Box::new(RelayedOrigin {
            remote_ip,
            helo_domain,
            iprev,
            spf_ehlo,
            spf_mail_from,
            asn_geo_data,
        }))
    }

    /// The sender the checks should judge: the original one behind a trusted relay, else the peer.
    pub fn origin_ip(&self) -> IpAddr {
        self.data.relayed.as_ref().map_or(self.data.remote_ip, |r| r.remote_ip)
    }

    pub fn origin_helo(&self) -> &str {
        self.data
            .relayed
            .as_ref()
            .map_or(self.data.helo_domain.as_str(), |r| r.helo_domain.as_str())
    }

    pub fn origin_spf_ehlo(&self) -> Option<&SpfOutput> {
        match &self.data.relayed {
            Some(r) => Some(&r.spf_ehlo),
            None => self.data.spf_ehlo.as_ref(),
        }
    }

    pub fn origin_spf_mail_from(&self) -> Option<&SpfOutput> {
        match &self.data.relayed {
            Some(r) => Some(&r.spf_mail_from),
            None => self.data.spf_mail_from.as_ref(),
        }
    }

    pub fn origin_iprev(&self) -> Option<&IprevOutput> {
        match &self.data.relayed {
            Some(r) => Some(&r.iprev),
            None => self.data.iprev.as_ref(),
        }
    }

    pub fn origin_asn_geo(&self) -> &AsnGeoLookupResult {
        self.data
            .relayed
            .as_ref()
            .map_or(&self.data.asn_geo_data, |r| &r.asn_geo_data)
    }
}
