# Sentinel

> **This folder is the Windows + Android version.** Move it out to its own place (or over the old project),
> then rename `github` to `.github` so GitHub runs the build. It still builds the same Windows app.

A basic personal Ethereum wallet for Windows. Creates a new wallet or imports a recovery phrase,
shows your ETH balance, sends and receives. Rust handles the keys; Tauri shows the interface.

## Get the Windows app

**With GitHub (nothing to install).** Push this folder to a repository. The included workflow builds it:
Actions tab > latest run > Artifacts > `Sentinel-windows`. Inside is `sentinel.exe`. No installer needed.

**On your PC.** Install Node.js, [Rust](https://rustup.rs) 1.95 or newer, and the Visual Studio Build Tools
with "Desktop development with C++". Then, in this folder:

    npm ci
    npm start        run the app while developing
    npm test         run the wallet tests
    npm run build    make target\release\sentinel.exe

If the build asks for CMake or NASM, install those too. Windows SmartScreen may warn about the app because it
is not code-signed. It uses the WebView2 runtime, which Windows 11 includes.

## Get the Android app

Phones with Android 9 or newer, 64-bit (almost every phone from the last several years).

1. **Make a signing key, once.** Android only installs an update over the old app if both were signed by the
   same key, and uninstalling deletes the wallet from the phone. On your PC, in a terminal:

       keytool -genkeypair -keystore sentinel.jks -alias sentinel -keyalg RSA -keysize 4096 -validity 10000

   (`keytool` comes with Java.) Choose a strong password. Keep `sentinel.jks` and its password backed up
   somewhere private, never in the repository.
2. **Give it to GitHub.** Repository > Settings > Secrets and variables > Actions > New repository secret:
   - `SENTINEL_KEYSTORE`: the file as Base64. In PowerShell:
     `[Convert]::ToBase64String([IO.File]::ReadAllBytes("sentinel.jks")) | Set-Clipboard`, then paste.
   - `SENTINEL_KEYSTORE_PASSWORD`: its password.
3. **Build.** Push, then Actions > latest run > Artifacts > `Sentinel-android`. Inside is the `.apk`.
4. **Install.** Copy the `.apk` to the phone and open it. Android asks you to allow installing from that app once.

Without step 2 the build still works, using a throwaway key: fine for trying the app, but each new build must be
installed fresh, which deletes the wallet from the phone (your recovery words bring it back).

### Android security

- Fingerprint unlock (Settings, after unlocking): your password is encrypted by a key in the phone's secure
  hardware, which only works after a strong fingerprint or face check. Adding a new fingerprint destroys the key,
  so fingerprint unlock turns itself off and the password is needed. The decrypted password goes straight to
  the Rust code, never to the page.
- Screenshots, screen recording and recent-apps previews are blocked.
- The wallet is never included in phone backups or copied to a new phone. Move with your recovery words.
- The app locks when you leave it for over a minute, and after 5 minutes without use.

## Coming from an earlier version

This app used to be called Eth Wallet. The first time Sentinel starts, it moves the saved wallet from
`%APPDATA%\Eth Wallet` to `%APPDATA%\Sentinel`, and your password stays the same. Close the old app first.
The old app will then act as if it has no wallet.

## Try it safely first

1. Choose "Create a new wallet" and write down its 12 words.
2. Switch to Sepolia, get free test ETH from a Sepolia faucet, and send some.
3. The app holds one wallet at a time. Use "remove wallet" on the lock screen before importing another.
4. Make your first real send a tiny one.

## How it protects your phrase

- It is encrypted with your password (scrypt + AES-256-GCM) in `%APPDATA%\Sentinel\vault.json`.
- Keys are used only in Rust. A new phrase is shown during setup; once saved, the page cannot read it.
- While unlocked, only the one account key is kept in memory, not the phrase. It is wiped on lock.
- The page cannot load anything from the internet or call anything except the commands in `src-tauri/src/main.rs`.
- Every send is confirmed in a native Windows dialog.
- The dollar value comes from Chainlink's public ETH/USD contract, read through the same Ethereum node as your balance,
  so no extra service is contacted. It is only for display and can lag the market a little.
- The moving squares on the menu ask the Ethereum node about the newest block every 12 seconds while the menu is open.
  The request does not include your address. Set `liveBlocks: false` in `ui/brand.js` to turn it off.
- It locks after 5 minutes without activity in the app, after 5 minutes with no keyboard or mouse use on the PC
  (read from Windows, so the page cannot fake it), and after the PC sleeps.
- Easy-to-guess passwords are refused, using the zxcvbn strength estimator: a password must need about 10^12
  guesses, because a stolen wallet file can be guessed at without limit. Wallets made earlier keep their password.
- Before preparing a send, it checks the node is on the expected network.
- A dishonest Ethereum node cannot inflate your fee: tips are capped at 10 gwei and fees over 0.05 ETH are refused.

Limits: text typed into the page passes through the browser engine, which keeps copies in memory even after locking.
Closing the app clears them, so close it when you are done rather than only locking it.
It cannot protect you from malware on the PC. It has not been audited by a security professional.
Keep your paper copy of the phrase: there is no password reset.

## Not supported yet

Tokens (ERC-20), NFTs, other chains, ENS names, connecting to websites, hardware wallets,
phrases with an extra passphrase ("25th word"), and non-standard account paths such as Ledger Live's.
Those assets are not lost. They just do not show here.

## Layout

- `core/` keys, encrypted storage, signing, Ethereum nodes (set in `core/src/networks.rs`). Tests in `core/tests/`;
  `hostile.rs` holds the attack tests. To check dependencies: `cargo install cargo-audit`, then `cargo audit`.
  It lists crypto-bigint 0.5.5 from the lock file, but that version is not compiled in (`cargo tree -i crypto-bigint@0.5.5`).
- `src-tauri/` the window, the confirmation dialogs, auto-lock and fingerprint unlock (`src/lib.rs`), shared by
  Windows and Android. `src-tauri/gen/android/` is the Android project.
- `ui/` everything visual. The name, motto and effect switches are in `ui/brand.js`, the logo is `ui/logo.svg`, and the colors are at
  the top of `ui/style.css`. Fonts (Tektur, JetBrains Mono) are open-licensed and bundled. It reaches the wallet only through `window.wallet`, defined in `ui/wallet-api.js`.
