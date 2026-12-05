## Raspberry Pi / VPN-Only HTTPS (Caddy Internal CA)

In this setup, Infumap is reachable only from WireGuard peers. It is not exposed to the public internet.

This is the more secure deployment profile because the Infumap and optional Grafana endpoints are not reachable from the public internet at all. The tradeoff is that every client must first join the WireGuard network.

Complete the shared baseline guide first:

- [Raspberry Pi / VPN common setup](raspberry-pi.md)

### Domain and DNS model

Choose a stable hostname for Infumap under a domain you control (for example, `infumap.yourdomain.tld`). Although not technically required, using a name you control reduces the risk of accidentally connecting to infrastructure controlled by someone else.

If you also want VPN-only Grafana, choose a second hostname (for example, `grafana.yourdomain.tld`).

#### Local DNS on VPS over WireGuard

Run `dnsmasq` on the VPS WireGuard address (`10.0.0.1`) and publish private DNS records that point to the Raspberry Pi WireGuard IP (`10.0.0.2`).

On the VPS (`10.0.0.1`):

    sudo apt update
    sudo apt install -y dnsmasq

Create `/etc/dnsmasq.d/infumap-vpn.conf`:

    interface=wg0
    bind-dynamic
    listen-address=10.0.0.1
    domain-needed
    bogus-priv
    no-resolv
    local-ttl=300
    server=1.1.1.1
    server=1.0.0.1
    address=/infumap.yourdomain.tld/10.0.0.2
    # Optional Grafana hostname:
    #address=/grafana.yourdomain.tld/10.0.0.2

`1.1.1.1` and `1.0.0.1` are Cloudflare public DNS resolvers. They are used here as upstream resolvers for all non-local
lookups because they are widely available, fast, and provide simple redundancy. You can replace them with your preferred
upstream resolvers (for example, Quad9 or Google Public DNS). `local-ttl=300` tells clients to cache local DNS mappings
for about five minutes, reducing repeated lookups from iPhone and laptop clients.

`wg0` and `10.0.0.1` do not exist until WireGuard starts. `bind-dynamic` allows `dnsmasq` to handle that dynamically
created interface. Also add an explicit systemd dependency so that `dnsmasq` starts only after WireGuard has brought
the interface up:

    sudo systemctl edit dnsmasq

Add the following override:

    [Unit]
    Requires=wg-quick@wg0.service
    After=wg-quick@wg0.service

Start and verify on the VPS:

    sudo dnsmasq --test
    sudo systemctl daemon-reload
    sudo systemctl enable dnsmasq
    sudo systemctl restart dnsmasq
    sudo systemctl status wg-quick@wg0 dnsmasq --no-pager
    nslookup infumap.yourdomain.tld 10.0.0.1

If you enabled Grafana DNS:

    nslookup grafana.yourdomain.tld 10.0.0.1

If UFW is enabled on the VPS, allow DNS only from the WireGuard subnet:

    sudo ufw allow in on wg0 from 10.0.0.0/24 to 10.0.0.1 port 53 proto udp
    sudo ufw allow in on wg0 from 10.0.0.0/24 to 10.0.0.1 port 53 proto tcp

Reboot the VPS once to verify that both services start in the correct order and that DNS survives a reboot:

    sudo reboot

After reconnecting:

    systemctl is-active wg-quick@wg0 dnsmasq
    nslookup infumap.yourdomain.tld 10.0.0.1
    nslookup example.com 10.0.0.1

Both services should report `active`. If `dnsmasq` fails, inspect its boot log and confirm that it is listening on port
53 on the WireGuard address:

    sudo journalctl -b -u dnsmasq --no-pager
    sudo ss -lntup | grep ':53'

If restarting `dnsmasq` after boot makes DNS work, check that the systemd override above is installed correctly with
`systemctl cat dnsmasq`; that symptom usually means `dnsmasq` started before `wg0` was ready. An `address already in use`
error instead means another DNS service is already listening on port 53 and must be reconfigured before `dnsmasq` can
start.

Configure name resolution for iPhone and macOS clients:

- iPhone: Open the WireGuard app, edit the tunnel, and set `DNS Servers` to `10.0.0.1` (this is the only practical option on iPhone).
- macOS: Prefer `/etc/hosts` entries for VPN-only hostnames instead of tunnel DNS. You can also set `DNS = 10.0.0.1` in the WireGuard config, but every lookup adds an extra hop to the VPS DNS resolver and introduces a dependency on `10.0.0.1` being available.

On macOS:

    sudoedit /etc/hosts

Add:

    10.0.0.2 infumap.yourdomain.tld
    # Optional Grafana hostname:
    #10.0.0.2 grafana.yourdomain.tld


### Run HTTPS with Caddy Internal CA

Install Caddy on the Pi:

    sudo apt update
    sudo apt install -y caddy

Create or update `/etc/caddy/Caddyfile`:

    {
        log {
            output file /var/log/caddy/access.log {
                mode 0600
                roll_size 10MiB
                roll_keep 5
                roll_keep_for 168h
            }
            format json
        }
    }

    infumap.yourdomain.tld {
        tls internal
        reverse_proxy 127.0.0.1:8000
    }

    # Optional Grafana hostname:
    #grafana.yourdomain.tld {
    #    tls internal
    #    reverse_proxy 127.0.0.1:3000
    #}

Reload and enable Caddy:

    sudo systemctl daemon-reload
    sudo systemctl enable caddy
    sudo systemctl restart caddy
    sudo systemctl status caddy

If `sudo systemctl status caddy` shows a warning about the `caddy` user not being in `sudoers` while trying to install its local root CA into the system trust store, that is expected when Caddy runs as an unprivileged systemd service. It does not prevent Caddy from serving HTTPS with `tls internal`; you still distribute `root.crt` to trusted clients manually in the next step.

### Trust Caddy's Root Certificate on Clients

Caddy's internal CA root certificate is stored on the Raspberry Pi at:

    /var/lib/caddy/.local/share/caddy/pki/authorities/local/root.crt

Copy that `root.crt` file to each trusted client.

On your Mac, open Terminal and add the public root certificate to your login keychain for HTTPS. Use the path to
the certificate you copied from the Pi.

```sh
security add-trusted-cert -r trustRoot -p ssl \
  -k "$HOME/Library/Keychains/login.keychain-db" "$HOME/Downloads/root.crt" && \
  security dump-trust-settings
```

Approve the macOS prompt if one appears. Check that the output includes your root's name, usually
`Caddy Local Authority - <year> ECC Root`. Then quit and reopen your browser and retry `https://infumap.yourdomain.tld`.

On iPhone:

- AirDrop the certificate to the phone (rename it to `.crt` if needed).
- Install it via `Settings -> General -> VPN & Device Management`.
- Enable full trust via `Settings -> General -> About -> Certificate Trust Settings`.

Any hostname issued by this Caddy internal CA (for example, `infumap.yourdomain.tld` and `grafana.yourdomain.tld`) will be trusted once this root is installed.

The Infumap CLI uses the client machine's trusted certificates. On macOS, trusting the root in your login
keychain also covers CLI commands run by that user.

### Optional P-384 CA for Multiple VPN Sites

Use this setup to replace Caddy's generated CA with an ECDSA P-384 CA and reuse it across VPN-only sites on the Pi.
Install the new root on each client once. For each project, add a site block and resolve its hostname to `10.0.0.2`
as described in [Domain and DNS model](#domain-and-dns-model).

Like Caddy's default local CA, this CA has no DNS name restrictions. Clients that trust its root can accept
certificates it issues for any hostname. A stolen signing key could therefore be used to impersonate unrelated
websites to those clients. Limit access to the signing keys and use this CA for private sites on clients you manage.

#### Generate the Root and Intermediate

Sign in to the Pi as `infumap` and create a private working directory at `~/infumap-p384`.

```sh
umask 077
mkdir "$HOME/infumap-p384" && cd "$HOME/infumap-p384"
```

After `cd` succeeds, run the remaining certificate commands from that directory using OpenSSL 3.
OpenSSL prompts for a passphrase to protect `root.key`.

```sh
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:secp384r1 \
  -aes-256-cbc -out root.key
openssl req -new -x509 -key root.key -sha384 -days 3650 \
  -subj '/CN=Infumap P-384 Root' \
  -addext 'basicConstraints=critical,CA:TRUE,pathlen:1' \
  -addext 'keyUsage=critical,keyCertSign,cRLSign' \
  -addext 'subjectKeyIdentifier=hash' \
  -out root.crt
```

Generate and sign the intermediate with the root. This gives the intermediate a lifetime of about nine years
within the root's ten-year lifetime. Caddy continues to renew the short-lived site certificates automatically.

```sh
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:secp384r1 \
  -out intermediate.key
openssl req -new -key intermediate.key -sha384 \
  -subj '/CN=Infumap P-384 Intermediate' -out intermediate.csr

cat > intermediate.ext <<'EOF'
basicConstraints = critical,CA:TRUE,pathlen:0
keyUsage = critical,keyCertSign,cRLSign
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid:always
EOF

openssl x509 -req -in intermediate.csr \
  -CA root.crt -CAkey root.key -CAcreateserial \
  -sha384 -days 3285 -extfile intermediate.ext -out intermediate.crt

openssl verify -CAfile root.crt intermediate.crt
openssl x509 -in root.crt -noout -fingerprint -sha256
```

Expect `intermediate.crt: OK`. The last command prints a long string after `Fingerprint=`. Keep it handy so you can
check that the `root.crt` you copy to your Mac contains the certificate you created.

Keep the generated files in the private `~/infumap-p384` directory on the Pi. `root.key` is passphrase-protected,
and `intermediate.key` is unencrypted. Use encrypted storage for any backups that contain private keys.

#### Install the CA Files on the Pi

On the Pi, copy the two CA certificates and the intermediate signing key into `/etc/caddy/infumap-pki`.

```sh
sudo install -d -o root -g caddy -m 0750 /etc/caddy/infumap-pki && \
  sudo install -o root -g caddy -m 0640 \
    "$HOME/infumap-p384/root.crt" \
    "$HOME/infumap-p384/intermediate.crt" \
    "$HOME/infumap-p384/intermediate.key" \
    /etc/caddy/infumap-pki/
```

#### Trust the Root and Switch Caddy

On your Mac, copy the public root certificate from the Pi using the `infumap-pi` SSH alias from the common guide.
Check that the string after `Fingerprint=` matches the one printed on the Pi before you trust the certificate.

```sh
scp infumap-pi:infumap-p384/root.crt "$HOME/Downloads/infumap-p384-root.crt" && \
  openssl x509 -in "$HOME/Downloads/infumap-p384-root.crt" -noout -fingerprint -sha256
```

After verifying the fingerprint, run the macOS Terminal command from
[Trust Caddy's Root Certificate on Clients](#trust-caddys-root-certificate-on-clients) with
`$HOME/Downloads/infumap-p384-root.crt` as the certificate path. Look for `Infumap P-384 Root` in the output. Use
the iPhone instructions there to trust the same certificate before switching Caddy. Keep the old root trusted
until you have verified all migrated sites.

Make a backup of `/etc/caddy/Caddyfile`. Put the global options block below at the very top of the file, above
your site blocks. Caddy uses a single global options block. Keep any existing global settings, such as logging,
inside the same outer braces as `pki`.

```caddyfile
{
    pki {
        ca infumap-p384 {
            root {
                cert /etc/caddy/infumap-pki/root.crt
                key /etc/caddy/infumap-pki/intermediate.key
            }
            intermediate {
                cert /etc/caddy/infumap-pki/intermediate.crt
                key /etc/caddy/infumap-pki/intermediate.key
            }
        }
    }
}
```

The repeated `key` path is intentional. Caddy requires a readable key file in `root` and uses only the configured
intermediate key for site signing. The root signing key stays in your private working directory. Leave
`sign_with_root` disabled.
See [Caddy's private CA configuration](https://caddyserver.com/docs/caddyfile/options#pki-options).

Put the `(vpn_tls)` snippet below the global block and above your site blocks. In each VPN-only site block you want
to migrate, replace `tls internal` with `import vpn_tls`.

```caddyfile
(vpn_tls) {
    tls {
        key_type p384
        issuer internal {
            ca infumap-p384
        }
    }
}

infumap.yourdomain.tld {
    import vpn_tls
    reverse_proxy 127.0.0.1:8000
}
```

Validate the configuration as the Caddy service user and reload only if validation succeeds.

```sh
sudo -u caddy -H caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile && \
  sudo systemctl reload caddy
```

From a VPN-connected client, open each migrated site in a browser. Check that its certificate chain shows
`Infumap P-384 Intermediate` and `Infumap P-384 Root`. If a site fails, restore the saved Caddyfile and reload.
Once every service that uses the old CA has migrated and been verified, remove the old root from your clients.

Check the installed intermediate's expiry on the Pi with
`sudo openssl x509 -in /etc/caddy/infumap-pki/intermediate.crt -noout -enddate`.
Before that date, sign a replacement with `root.key` and `root.crt` from `~/infumap-p384`. Choose an expiry within
the root's remaining lifetime or replace the root as well. Install the replacement in a new directory and give it a
new Caddy CA ID. Update the snippet to use that ID, then validate, reload, and verify the new chain. If the root
expires or you lose its key or passphrase, create a new CA and install its root on your clients before switching Caddy.

### Keep Access VPN-Only

On the Raspberry Pi, keep inbound `443/tcp` restricted to the WireGuard subnet, as configured in the common guide:

    sudo ufw status verbose

On the VPS, do not configure DNAT forwarding for `80/443` to the Raspberry Pi.

If you previously configured the public internet profile, remove the `80/443` DNAT and MASQUERADE rules from `/etc/ufw/before.rules`, run `sudo ufw reload`, and remove any VPS UFW routed allow rules that forward public `80/443` traffic to `10.0.0.2`.

### Verification

From a VPN-connected admin client:

    ping infumap.yourdomain.tld
    curl -I https://infumap.yourdomain.tld
    curl -I https://grafana.yourdomain.tld   # if enabled
    ssh infumap@10.0.0.2

If HTTPS fails, check the Caddy logs:

    sudo journalctl -u caddy -n 200 --no-pager

For CLI use on a machine where you cannot add the root to the operating system's trust store, pass the public
root certificate file to the CLI for that command. Use the certificate for the CA that signed the site's chain.

    INFUMAP_CA_CERT="$HOME/Downloads/root.crt" infumap login

### Maintenance

- `tls internal` certificates are issued and renewed automatically by Caddy; no cron job is required.
- For Caddy's generated CA, preserve its PKI state (`/var/lib/caddy/.local/share/caddy/pki`) in backups so client trust remains stable across rebuilds.
- For the custom P-384 CA, track the intermediate's expiry. A protected backup of `/etc/caddy/infumap-pki` lets you restore the current chain while its certificates are valid.
- If Caddy's root CA changes, redistribute the new `root.crt` to all client trust stores.
- After hostname or Caddyfile changes, reload Caddy and verify with `curl -I https://infumap.yourdomain.tld`.
