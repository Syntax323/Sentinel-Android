// The only bridge between the page and the Rust wallet. A newly created phrase is shown once
// for backup. After a wallet is saved, there is no way to read its phrase or key from here.
(() => {
  const { invoke } = window.__TAURI__.core;
  // Rust sends errors as plain strings; turn them into normal Error objects.
  const call = (cmd, args) => invoke(cmd, args).catch((e) => { throw new Error(String(e)); });
  window.wallet = Object.freeze({
    state: () => call('state'),
    beginImport: (phrase) => call('begin_import', { phrase }),
    draftAccounts: (start) => call('draft_accounts', { start }),
    cancelSetup: () => call('cancel_setup'),
    beginCreate: () => call('begin_create'),
    createdWords: () => call('created_words'),
    confirmBackup: (answers) => call('confirm_backup', { answers }),
    finishSetup: (index, password) => call('finish_setup', { index, password }),
    unlock: (password) => call('unlock', { password }),
    lock: () => call('lock'),
    biometricStatus: () => call('biometric_status'), // { available, enabled }
    enableBiometric: (password) => call('enable_biometric', { password }),
    disableBiometric: () => call('disable_biometric'),
    biometricUnlock: () => call('biometric_unlock'),
    balance: (network) => call('balance', { network }),
    ethPrice: (network) => call('eth_price', { network }), // { usd, minutesOld }, or null on test networks
    latestBlock: (network) => call('latest_block', { network }), // { number, transactions, fullness }
    txStatus: (network, hash) => call('tx_status', { network, hash }),
    copyAddress: () => call('copy_address'),
    openExplorer: (network, kind, id) => call('open_explorer', { network, kind, id }),
    send: (request) => call('send', { request }), // { network, to, amount, max }
    forget: () => call('forget'),
    onLocked: (fn) => window.__TAURI__.event.listen('locked', () => fn()),
  });

  // Tell the auto-lock timer that someone is here.
  let last = 0;
  for (const type of ['pointerdown', 'pointermove', 'keydown', 'wheel']) {
    addEventListener(type, () => {
      if (Date.now() - last < 5000) return;
      last = Date.now();
      call('touch').catch(() => {});
    }, { passive: true });
  }
})();
