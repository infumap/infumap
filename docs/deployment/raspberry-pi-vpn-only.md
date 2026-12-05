## Raspberry Pi / VPN-Only HTTPS (Caddy with a P-384 CA)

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


### Set Up HTTPS with Caddy and a P-384 CA

This setup uses an ECDSA P-384 certificate authority (CA) for VPN-only sites on the Pi. Each client trusts
the root certificate once. To add another project, configure its hostname as described in
[Domain and DNS model](#domain-and-dns-model) and add a Caddy site block that uses the same CA.

Clients that trust this CA can accept certificates it issues for any hostname. A stolen signing key could
therefore be used to impersonate unrelated websites to those clients. Limit access to the signing keys and
install the root only on clients you manage.

Install Caddy and OpenSSL on the Pi.

```sh
sudo apt update
sudo apt install -y caddy openssl
```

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

#### Trust Caddy's Root Certificate on Clients

On your Mac, copy the public root certificate from the Pi using the `infumap-pi` SSH alias from the common guide.
Check that the string after `Fingerprint=` matches the one printed on the Pi before you trust the certificate.

```sh
scp infumap-pi:infumap-p384/root.crt "$HOME/Downloads/infumap-p384-root.crt" && \
  openssl x509 -in "$HOME/Downloads/infumap-p384-root.crt" -noout -fingerprint -sha256
```

After verifying the fingerprint, add the root to your Mac's login keychain for HTTPS.

```sh
security add-trusted-cert -r trustRoot -p ssl \
  -k "$HOME/Library/Keychains/login.keychain-db" "$HOME/Downloads/infumap-p384-root.crt" && \
  security dump-trust-settings
```

Approve the macOS prompt if one appears. Check that the output includes `Infumap P-384 Root`, then quit and reopen
your browser. The Infumap CLI also uses the login keychain for commands run by that user.

On iPhone, AirDrop `infumap-p384-root.crt` from your Mac. Install it in **Settings → General → VPN & Device
Management**, then enable full trust for `Infumap P-384 Root` in **Settings → General → About → Certificate
Trust Settings**.

#### Configure Caddy

Back up `/etc/caddy/Caddyfile`, then edit it on the Pi.

```sh
sudo cp -a /etc/caddy/Caddyfile /etc/caddy/Caddyfile.backup &&
  sudoedit /etc/caddy/Caddyfile
```

Use the configuration below with your hostname. Caddy's single global options block goes at the top of the
file. If you already have global settings, merge them inside that block. Put the `(vpn_tls)` snippet below it
and use `import vpn_tls` as the TLS configuration for each VPN-only site block. Uncomment the Grafana site
block if you set up Grafana.

```caddyfile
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

#grafana.yourdomain.tld {
#    import vpn_tls
#    reverse_proxy 127.0.0.1:3000
#}
```

The repeated `key` path is intentional. Caddy requires a readable key file in `root` and uses the configured
intermediate key for site signing. The root signing key stays in your private working directory. Leave
`sign_with_root` disabled. See [Caddy's private CA configuration](https://caddyserver.com/docs/caddyfile/options#pki-options).

Validate the configuration as the Caddy service user. If validation succeeds, enable Caddy and reload it.

```sh
sudo -u caddy -H caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile && \
  sudo systemctl enable --now caddy && \
  sudo systemctl reload caddy
```

If Caddy logs a warning about installing the root into the Pi's system trust store, the service can still serve
HTTPS to clients that have already installed the root.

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

Open each site in a browser and check that its certificate chain shows `Infumap P-384 Intermediate` and
`Infumap P-384 Root`. If you changed an existing Caddy setup and a site fails, restore the saved Caddyfile and reload.

If HTTPS fails, check the Caddy logs:

    sudo journalctl -u caddy -n 200 --no-pager

For CLI use on a machine where you cannot add the root to the operating system's trust store, pass the public
root certificate file to the CLI for that command.

    INFUMAP_CA_CERT="$HOME/Downloads/infumap-p384-root.crt" infumap login

### Maintenance

Caddy renews site certificates automatically. Keep an encrypted backup of the installed CA files so you can
restore the current chain while its certificates are valid. On the Pi, check the expiry of the intermediate
listed in your Caddyfile.

```sh
sudo openssl x509 -in /etc/caddy/infumap-pki/intermediate.crt -noout -enddate
```

Before that date, sign a replacement with `root.key` and `root.crt` from `~/infumap-p384`. Choose an expiry within the
root's remaining lifetime. Install the replacement in a new directory and update the file paths in the `pki`
block. Change the CA ID in **both** the `pki` block and the `issuer internal` block in `(vpn_tls)`. Caddy uses
the ID to find previously issued site certificates, so changing it makes Caddy issue fresh chains. Validate
and reload Caddy, then check the intermediate's expiry in the browser on each site.

If the root expires or you lose its key or passphrase, create a new CA and install its root on your clients
before switching Caddy. Remove the previous root from each client after verifying all sites.
