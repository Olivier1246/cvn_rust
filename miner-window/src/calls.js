// What the screen asks the program. Each goes to the function of the same
// name in `src-tauri/src/main.rs`.
import { invoke } from '@tauri-apps/api/core';

export function WindowSettings() {
  return invoke('window_settings');
}

export function StartMiner(address, threads, pool, trustedNode, runPool, poolFeePercent, miner, fastMinerPath) {
  return invoke('start_miner', { address, threads, pool, trustedNode, runPool, poolFeePercent, miner, fastMinerPath });
}

export function StopMiner() {
  return invoke('stop_miner');
}

export function MinerNow(address, follow, after) {
  return invoke('miner_now', { address, follow, after });
}

export function CheckPoolPort(host) {
  return invoke('check_pool_port', { host });
}
