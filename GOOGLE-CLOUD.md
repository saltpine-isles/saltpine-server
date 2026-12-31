# Your own server on Google Cloud, without a computer that stays on

Google gives every billing account [one small machine for free](https://docs.cloud.google.com/free), and that is enough for Saltpine and a group of friends. You need a Google account with billing set up. You need no domain and nothing installed.

> **How far to trust this.** We did it once, on 25 December 2026, with a domain of our own: the script made the machine, https came up by itself, and people played on it. That is all the experience there is. **Without a domain it should work, but we have not tried it on a real machine**: the settings are right as far as Caddy can tell, and the certificate for a bare address is new. We also have not lived through a month's bill, so the costs below are what Google's pages say and not what we paid. **The server has since been rewritten in Rust**, and that has not been built on such a machine yet: it is small and should fit easily. If something goes wrong for you, or goes right, please open an issue and say so.

1. Make a project at https://console.cloud.google.com and link it to your billing account.
2. Open https://shell.cloud.google.com, a terminal in the browser, and choose the project: `gcloud config set project YOUR-PROJECT`
3. Fetch the script, read it if you like, and run it:

```sh
curl -O https://raw.githubusercontent.com/saltpine-isles/saltpine-server/main/google-cloud.sh
bash google-cloud.sh
```

It asks you to choose two words: one your friends enter once, and one for admins, who look after the worlds. Then it prints an address. The machine then builds the server, which is slow on one so small: allow half an hour the first time. After that the game is at `https://` and that address. Do not take words that are easy to guess: whoever has the admins' can change or delete every world.

**With a name of your own:** `bash google-cloud.sh islands.example.org`, then add the DNS record it prints (type A). https starts by itself once the name leads there.

**When there is a new version** your server does not change by itself. It fetches the newest one whenever the machine starts, so you choose the moment: `reset`, below. The world is kept, and people can go on playing the old version while the new one is built.

**A machine from before there were admins** needs the script once more: fetch it again and run it the same way as the first time, with the name if you gave one. It asks for the admins' word, tells the machine how the new version starts, and changes nothing else. Then `reset`. Until then worlds can be played but not started, loaded or saved.

## What it costs

The machine and its disk are free as long as it is your only one of the kind, and [200 GB of traffic a month](https://cloud.google.com/blog/products/networking/standard-tier-network-now-includes-200-gb-data-transfer-per-month) are as well. The copies of the disk, one a night, may cost a few cents. Prices change: set a budget alert (Billing → Budgets & alerts), which warns you but stops nothing. Leave the machine on: while it is off, its address costs several dollars a month.

## Afterwards

```sh
Z="--zone us-east1-b"
gcloud compute instances get-serial-port-output saltpine $Z | grep startup | tail -30     # how the start is going
gcloud compute instances reset saltpine $Z                                                # the newest version; the world stays
gcloud compute instances add-metadata saltpine $Z --metadata word=NEW-WORD                # another word, then reset; admin=NEW-WORD for the admins'
```

To take it all away, **with the world in it**:

```sh
gcloud compute instances update saltpine $Z --no-deletion-protection
gcloud compute instances delete saltpine $Z
gcloud compute addresses delete saltpine --region us-east1
```

The nightly copies stay, and cost a little, until you delete them under Compute Engine → Snapshots.
