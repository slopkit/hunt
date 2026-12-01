# Egress harness for SlopKit Hunt: DNS override + test CA

Date: 2026-12-01. Marker legend: [V] = verified this session from a fetched/searched source; [U] = unverified, from prior knowledge or inference. Verification this session was shallow (several fetches failed or returned truncated pages), so treat [U] items as to-check before design lock.

## 1. Core finding

No existing project covers the whole requirement set (runtime host list, per-env CA, on-demand leaf certs, trust distribution, unmatched-call policy). The parts exist as separate tools. The DNS layer and the trust-distribution layer are best done with existing Kubernetes primitives. The missing piece is a small "TLS front" that terminates TLS for any overridden SNI, mints leaf certs on demand from the env CA, and forwards to the stub or applies an unmatched-call policy. That piece plus a control API is what we would build.

## 2. Components evaluated

### DNS override

**CoreDNS `rewrite` / `hosts` / `template` plugins** (coredns.io, Apache-2.0, Go, CNCF graduated, very active) [U on license/status, V on usage].
- `rewrite name api.stripe.com stub.hunt.svc.cluster.local` answers the CNAME-style rewrite in-cluster; `hosts` returns a fixed IP; `template` can answer a regex of names. A CoreDNS write-up shows the rewrite approach ([coredns.io](https://coredns.io/2017/05/08/custom-dns-entries-for-kubernetes/)) [V].
- Names not matched fall through to `forward`, so everything else resolves normally. This meets "others pass to real DNS".
- Runtime change: edit the ConfigMap; the `reload` plugin picks it up (~30s default interval) [U on timing]. `hosts` with `reload` and a mounted file is the most dynamic.
- Caveat: only affects pods using cluster DNS. Apps with hardcoded resolvers (8.8.8.8), DoH, or `hostNetwork` bypass it. Also note CoreDNS `rewrite name` rewrites the query and answer, so clients see the original name in the answer [U].
- Docker / plain host: run CoreDNS (or dnsmasq) standalone and point the container/host resolver at it, or use `extra_hosts`/`/etc/hosts`.

**k3s CoreDNS customization.** k3s mounts an optional `coredns-custom` ConfigMap in `kube-system`; keys ending `.server` become extra server blocks, `.override` are imported into the default server block, `.override.start` is imported before the kubernetes plugin ([k3s PR 4397](https://github.com/k3s-io/k3s/pull/4397)) [V from search snippets]. Overrides cannot replace options already set in the default block (DigitalOcean doc for the analogous setup) [V]. The default k3s CoreDNS manifest is rewritten on server restart, so the custom ConfigMap, not an edit of the default, is the right hook. Check "No files matching import glob" in CoreDNS logs on older versions [V]. The k3s docs page I fetched says nothing about this, so the mechanism is documented in the PR, not the main networking page [V].
- Fit: high for k3s. Our kubenix deploy can ship the ConfigMap, or Hunt can patch it at runtime via the Kubernetes API.

**SAP dns-masquerading-operator** ([github](https://github.com/SAP/dns-masquerading-operator)) [V]. Apache-2.0, Go, CRD `MasqueradingRule` (group `dns.cs.sap.com/v1alpha1`, `from`/`to`, wildcard in `from` allowed if `to` is a DNS name). Generates CoreDNS rewrite/hosts rules. 237 commits, renovate in use, but only 2 stars and no GitHub Releases listed, so low adoption. It is the closest existing "host list as a CRD" (fits the runtime API requirement) but is tied to an in-cluster CoreDNS config shape and is a niche project. Candidate to reuse or to copy the pattern from. Needs to be checked for compatibility with the k3s `coredns-custom` layout [U].

### Trust (CA creation and distribution)

**cert-manager `CA` Issuer** (cert-manager.io, Apache-2.0, Go, CNCF, very active) [U on license]. A `Certificate` with `isCA: true` (self-signed issuer) plus a `CA` Issuer gives a per-environment CA; leaf certs for overridden hostnames are normal `Certificate` resources. Already present in the target deployments (cert-manager is part of the Push stack), so zero new dependency. Limitation: leafs are per-`Certificate` object with a fixed dnsNames list, so changing the host list means changing objects (a wildcard-free list is fine; reissue is quick). Better: one leaf with all overridden names as SANs, or the on-demand front below.

**trust-manager** ([docs](https://cert-manager.io/docs/trust/trust-manager/)) [V]. cert-manager sub-project. Cluster-scoped `Bundle` CR; sources `configMap`, `secret`, `inLine`, `useDefaultCAs`; targets ConfigMap (default), Secret (since v0.7.0, must be enabled), JKS (v0.5.0+, default password `changeit`), PKCS#12 (v0.7.0+). Namespace selector via `matchLabels`; an empty selector syncs everywhere now, with a warned future change [V]. `useDefaultCAs` + our test CA in one bundle gives "public roots + test CA", which is exactly what an app needs. Chart v0.26.0 uses `trust-pkg-debian-trixie` [V]. License not stated on the page; Apache-2.0 expected [U].
- Does not mutate pods. Pods must mount the ConfigMap/Secret and set env vars. See section 4.

**Mutating-webhook CA injectors.** Searched memory, found nothing authoritative this session [U]. Known-ish options: Istio/Linkerd do not inject app CAs; `cert-manager csi-driver` mounts per-pod certs (not trust bundles); Kyverno or a small custom webhook can add volume + env to labelled pods. Kyverno (Apache-2.0, Go, CNCF) mutate policy is the lowest-effort way to implement "minimal app changes" if the kubenix deploy cannot add the mount directly [U]. For Hunt-owned deploys, adding the mount in kubenix is simpler than a webhook.

**smallstep step-ca** (smallstep/certificates, Apache-2.0, Go, active) [U]. Full ACME/JWK CA with API; can issue short-lived leafs, supports ACME so Traefik/Caddy could pull certs. Heavier than needed. Consider only if we want a real CA service with an API instead of cert-manager.

**mkcert** (FiloSottile/mkcert, BSD-3, Go, low-activity) [U]. Local dev only; installs CA into system/browser/Java stores of one machine. Useful for the plain-host/docker mode and as reference for which trust stores to touch. Not a Kubernetes tool.

### Interception / stub servers

**mitmproxy** (mitmproxy.org, MIT, Python, very active) [U on license]. Transparent mode needs iptables REDIRECT and original-destination lookup, plus the CA installed on the client ([docs](https://docs.mitmproxy.org/stable/howto/transparent/)) [V]. Requires gateway/iptables control, hostile to k8s pod networking. Better used in reverse mode behind a DNS override (listen on 443, mint leafs by SNI from its own CA at `~/.mitmproxy`, we can supply our CA there) [U]. Python addons give per-flow policy (unmatched = passthrough/block/record). Good candidate as the TLS front plus policy engine. Runtime control via addon or the mitmweb API [U]. Drawbacks: per-host config reload needs addon code; HTTP/2 and WebSocket fine, non-HTTP protocols not.

**Hoverfly** (SpectoLabs, Apache-2.0, Go) [U]. Forward proxy/capture-simulate with admin REST API (modes: capture, simulate, spy, synthesize, modify) and a CA it generates and exposes; "spy" mode = simulate matched, passthrough unmatched, which is exactly the unmatched policy we want ([O'Reilly](https://www.oreilly.com/content/modern-http-service-virtualization-with-hoverfly/) describes proxy interception) [V on proxy, U on modes]. Primarily proxy-based (apps need HTTP_PROXY), though it can be put behind DNS override as a web server with `-webserver` mode [U]. Maintenance has slowed in recent years [U].

**Toxiproxy** (Shopify, MIT, Go). TCP proxy for fault injection (latency, resets). Not a stub or TLS terminator; useful later for failure-mode scenarios [U].

**Envoy / Istio ServiceEntry + VirtualService; Linkerd; Cilium.** Istio can route egress hostnames to an in-mesh stub (ServiceEntry with `resolution: DNS`/`STATIC`, VirtualService with TLS SNI routing) with no DNS or CA change at all if the stub receives TLS passthrough, but the app still expects a valid cert for api.stripe.com, so trust is still required, and it demands a mesh in every environment. Overkill for k3s+Traefik targets [U]. Linkerd does not do egress hostname redirection in the same sense (egress policy is newer, limited) [U]. Cilium has DNS-aware (FQDN) network policy and L7 egress, mostly allow/deny not redirect [U]. All three: reject as the primary approach; revisit only if an env already runs one.

**Speedscale proxymock** ([license](https://docs.speedscale.com/proxymock/how-it-works/license/)) [V]. CLI is closed source; free for non-commercial OSS and orgs under 250 staff and under US$10M revenue; extension is open source. Uses `http_proxy`/`https_proxy` env and `proxymock mock`; unmatched requests default to passthrough [V]. Proxy-based, closed, license-restricted: reject as a wrap target.

**Keploy** (Apache-2.0, Go, eBPF-based record/replay) [U]. Linux eBPF interception can capture without proxy env, but it is built for test generation, needs privileges, and is heavy for k8s. Not a fit as harness.

**WireMock** (Apache-2.0, Java, very active) [U]. Has an HTTPS server and a browser-proxy mode (`--enable-browser-proxying`) with CA support; on its own it can serve many hostnames if given a keystore with SANs for each. Good stub engine (admin API, stateful scenarios, proxying/record, `proxyBaseUrl` fall-through for unmatched). SNI-based dynamic cert minting is not native [U]. Likely our stub of choice for HTTP semantics, but the cert/SNI part must be handled by the front. WireMock Cloud is commercial ([wiremock.io](https://www.wiremock.io/use-case/3rd-party)) [V].

**MockServer** (mock-server.com, Apache-2.0, Java) [U]. Generates a dynamic CA and per-host certs on the fly, acts as a proxy and a mock, REST API to add expectations at runtime. Of the stub servers, it is the closest to "terminate TLS for arbitrary SNI with a configurable CA" (it has `dynamicallyCreateCertificateAuthorityCertificate`, custom CA via `certificateAuthorityPrivateKey`/`certificateAuthorityCertificate` properties) [U, check]. Maintenance has been slower in recent years [U].

**Mockintosh** (Apache-2.0, Python) [U]. Config-file based, supports multiple hostnames in one file, but small community; weaker fit.

**Mockttp** (httptoolkit, Apache-2.0, TypeScript) [U]. Library: generate CA, serve HTTPS with on-demand leafs by SNI, rules via API, passthrough for unmatched. A Node/Bun library that can be embedded. Search snippet confirms the "generate a CA, give it to Mockttp, make your client trust it" pattern ([docsearch](https://docsearch.algolia.com/mcp/docs/repo/httptoolkit/mockttp)) [V]. Strong candidate if the harness is written in TypeScript.

**INetMock** (gitlab.com/inetmock/inetmock, Go) [V that it exists, mocks HTTP/HTTPS/DNS/DoT, can act as HTTP proxy]. Malware-analysis oriented, small project; interesting only as prior art for "DNS + TLS + mock in one process".

**Caddy `tls internal` + on-demand TLS** (Apache-2.0, Go, active) [U]. Caddy can run its own internal CA and issue leafs on first SNI hit (`on_demand` with an `ask` endpoint to approve names). Then `reverse_proxy` to the stub. Can load an externally provided root and intermediate. Very good for a tiny, robust TLS front with a runtime admin API (`/config`) [U].

**Traefik** (already in env). TLS options and a `TLSStore` default cert; one cert with many SANs works, no on-demand minting against a private CA (ACME resolver only). Routing by `Host` is fine; can serve the overridden hostnames to the stub with an IngressRoute. Hence Traefik can be the front only if we pre-issue a SAN cert via cert-manager and reload on host change [U].

**Existing "egress mock harness for k8s" projects.** Searches this session found none specific to this combo; only generic CoreDNS rewrite guides ([oneuptime](https://oneuptime.com/blog/post/2026-02-09-coredns-rewrite-plugin-transform/markdown)) and WireMock-on-k8s talks ([speakerdeck](https://speakerdeck.com/onenashev/wiremock8s-mocking-your-apis-in-kubernetes)) [V]. Microcks and LocalStack are adjacent (spec-driven mocks; AWS emulation) [U]. The space appears empty, so there is no off-the-shelf wrap.

## 3. Trust-store handling by runtime

| Runtime | Mechanism | Status |
|---|---|---|
| OpenSSL / curl / Python requests / Go / Ruby on Debian-like images | System store `/etc/ssl/certs/ca-certificates.crt`; or env `SSL_CERT_FILE` (OpenSSL, Go on Linux), `SSL_CERT_DIR`, `REQUESTS_CA_BUNDLE`, `CURL_CA_BUNDLE`, `GIT_SSL_CAINFO` | [U] standard behavior |
| Node | `NODE_EXTRA_CA_CERTS=/path/ca.pem` adds to bundled roots, read once at process start; `--use-system-ca` / `NODE_USE_SYSTEM_CA=1` trusts the OS store (added around v22.15/v23.8) | CLI doc page appears to list both options [V on existence], versions [U] since fetch truncated |
| Bun | Search found reports that `fetch` does not honor `NODE_EXTRA_CA_CERTS` and that people pass `tls: { ca }` per request; reports are about Bun bundled in a CLI and may be version-dependent | [V] reports exist, [U] current Bun behavior, test needed. Bun does support `--use-system-ca`-like options? [U] unknown |
| Java | Truststore, not PEM: `-Djavax.net.ssl.trustStore=/path/ts.p12 -Djavax.net.ssl.trustStorePassword=...` via `JAVA_TOOL_OPTIONS`; trust-manager can emit JKS/PKCS#12 [V]. Replacing `trustStore` drops the default roots, so the bundle must include public CAs (`useDefaultCAs`) [V for feature] |
| .NET | `SSL_CERT_FILE`/`SSL_CERT_DIR` on Linux [U] |
| Rust reqwest | See below | mixed |

**Rust caveat.**
- reqwest 0.13 (released Dec 2025) made rustls the default and uses `rustls-platform-verifier` by default; rustls roots features were removed, `tls_certs_only(...)` is the way to give a custom set ([seanmonstar blog](https://seanmonstar.com/blog/reqwest-v013-rustls-default/), search summary) [V].
- On Linux platform-verifier uses the system store, discovered via rustls-native-certs/openssl-probe logic; rustls-native-certs checks `SSL_CERT_FILE` first [V from search summary]. Whether the 0.13 default verifier honors `SSL_CERT_FILE` is not confirmed [U]; test it before relying on it. Platform-verifier on Linux may only read the system store and ignore env vars [U].
- reqwest <= 0.12 with `rustls-tls` (webpki-roots) ignores the system store and `SSL_CERT_FILE` entirely. Fix options in app code: enable `rustls-tls-native-roots` feature (uses rustls-native-certs, honors `SSL_CERT_FILE`/`SSL_CERT_DIR`), or call `add_root_certificate` with a PEM from an env var. `native-tls` (OpenSSL) honors `SSL_CERT_FILE` [U].
- Practical rule for Hunt: put the CA into the system store of the image or mount at the canonical path, set `SSL_CERT_FILE` as well, and run a startup "trust probe" per app (see risks). For webpki-roots-pinned Rust apps a one-line Cargo feature change or env-var-driven `add_root_certificate` is required. This is the only runtime where app change is likely unavoidable.

## 4. Delivery of trust to pods (minimal app change)

1. trust-manager `Bundle` (test CA + `useDefaultCAs`) targets ConfigMap/Secret `hunt-ca-bundle` in labelled namespaces [V].
2. Kubenix deploy adds, for Hunt-enabled envs, a volume mount at `/etc/hunt/ca/` and env: `SSL_CERT_FILE`, `NODE_EXTRA_CA_CERTS`, `REQUESTS_CA_BUNDLE`, `CURL_CA_BUNDLE`, `JAVA_TOOL_OPTIONS` (truststore). Preferably done through a deploy-tool option (`hunt.trust = true`) rather than per-app edits. If a deploy tool cannot be changed, a Kyverno mutate policy can add the same volume/env to pods with a label [U].
3. Cannot-edit images: init container that copies the bundle into `/etc/ssl/certs` via emptyDir (overlay) [U].
4. Docker/plain host: bind-mount the bundle + same env; on plain hosts, `update-ca-certificates` and optionally mkcert-like Java import.

## 5. Recommendation: wrap vs build

Wrap (do not reimplement):
- DNS: CoreDNS (k3s `coredns-custom` ConfigMap; standalone CoreDNS or dnsmasq for docker/host). Optionally borrow the CRD idea from the SAP operator rather than depending on it.
- CA + leafs for the stub's static cert path: cert-manager CA Issuer. Trust distribution: trust-manager Bundle.
- Stub engine: WireMock (or MockServer) for HTTP semantics, scenarios, record, fall-through proxying. Pick one and hide it behind our API.

Build (small, the real product):
- `hunt-egress` control service plus TLS front. Decide front: Caddy (on-demand internal issuance, admin API) vs a small custom Go/Rust or TS (Mockttp) service. Favor the custom/Mockttp or Caddy option because it avoids a cert-manager round trip each time the host list changes. Needs a prototype bake-off.

## 6. Sketch of the standalone product ("egress harness")

Components:
1. **Controller/API** (single binary or container). Holds desired state: host list, policies, CA reference.
2. **CA manager**: per-env root CA (cert-manager `Certificate isCA`, or generated and stored in a Secret); publishes public cert into trust-manager source Secret. Private key never leaves the env.
3. **DNS driver**: renders overrides to the target: k8s (`coredns-custom` ConfigMap with `hosts`/`rewrite`), docker (CoreDNS container), host (dnsmasq/hosts). Default upstream via `forward`.
4. **TLS front** listening on 443 (and 80): SNI-based leaf minting for hosts on the list only; others rejected; forwards to stub by Host.
5. **Stub engine** (WireMock) behind the front.
6. **Trust distribution**: bundle + deploy-tool integration + optional Kyverno policy.
7. **Unmatched policy** (per host or global): `fail` (501 with diagnostic body naming host/path), `passthrough` (resolve real IP via upstream resolver, bypassing override, proxy), `record-then-fail`, `allow-list`. The front must use an explicit upstream resolver for passthrough or it will loop through its own DNS override.

API sketch (REST + CLI `hunt-egress ...`):
- `PUT /hosts` with `[{name:"api.stripe.com", stub:"stripe", unmatched:"fail"}]`, `POST /hosts`, `DELETE /hosts/{name}`, `GET /hosts`.
- `GET /ca` (public PEM), `POST /ca/rotate`.
- `GET /calls?host=&since=` journal of every call (matched/unmatched), used by Hunt assertions.
- `POST /reset`, `GET /health` incl. `GET /probe` (see below).
- CLI: `hunt-egress apply -f hosts.yaml`, `status`, `ca export`, `probe <deployment>`.

How Hunt drives it:
- Env setup: ensure harness deployed (via Push/kubenix module), apply host list for the scenario set, `probe` each target app, then run scenarios.
- Per scenario: reset stub state, register stub expectations through the same API (proxied to WireMock admin), run the flow against the real product, then read `/calls` to assert that expected third-party calls happened, no unmatched ones occurred.
- Teardown: remove host list; DNS reload returns real resolution.

Trust probe: a short-lived pod/exec (or app-provided endpoint) that connects to a hostname on the list using the app's runtime and expects the stub cert chain. Catches the Rust/Bun/Java cases before tests run.

## 7. Open risks

- Rust rustls/webpki-roots apps and Bun may silently ignore the CA [partly V]. Mitigation: probe; document required app config; reqwest 0.13 default behavior must be tested [U].
- DNS bypass: hardcoded resolvers, DoH, `hostNetwork`, IPv6 AAAA answers (return AAAA or NODATA consistently), NodeLocal DNSCache caching, CoreDNS reload delay and client DNS TTL caching (JVM caches DNS, default 30s unsecured / forever with a security manager [U]).
- Cert pinning (mobile SDKs, some Stripe/Twilio server libs? generally not for server SDKs [U]) or SDKs with embedded CA bundles (e.g. Python `certifi`-based clients ignoring `SSL_CERT_FILE`; `requests` needs `REQUESTS_CA_BUNDLE`) [U].
- Non-HTTP egress (SMTP to smtp.sendgrid.net:587 STARTTLS, gRPC, WebSocket, raw TCP): front must support SNI on other ports or speak SMTP; the DNS+CA decision does not cover protocols where TLS arrives after STARTTLS without SNI [U].
- Real egress still possible by IP (SDK with fallback IPs) or via a different hostname not on the list; unmatched policy only applies to overridden hosts. Consider an optional NetworkPolicy deny-by-default for egress (Cilium FQDN policies could help here) [U].
- Security: the test CA must be env-scoped and never trusted outside test envs; production overlay must not include the bundle; name-constrain the CA (X.509 nameConstraints permitted DNS names = override list) to limit blast radius, if the supported clients enforce it [U on client support].
- Dynamic host list changes: DNS reload lag and negative caching; plan for explicit "apply and wait until resolved" in the API.
- Stub engine on Java adds memory footprint in small k3s nodes [U].
- Tooling facts marked [U] above (licenses, MockServer CA options, Caddy on-demand, Kyverno approach, Bun) need a short spike before commitment.
