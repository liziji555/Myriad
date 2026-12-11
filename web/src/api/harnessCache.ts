import { api } from "./client";
import type { HarnessProbe } from "./types";

let cachedProbes: HarnessProbe[] | null = null;
let inflight: Promise<HarnessProbe[]> | null = null;

/** 同步读取已缓存的本机 Harness 探测结果（未探测过返回 null）。 */
export function getCachedHarnesses(): HarnessProbe[] | null {
  return cachedProbes;
}

/** 预热或读取本机已安装的外部 Harness 列表，避免打开菜单或新建 Bot 弹窗时二次跳动。 */
export function loadHarnesses(force = false): Promise<HarnessProbe[]> {
  if (!force && cachedProbes !== null) return Promise.resolve(cachedProbes);
  if (!force && inflight) return inflight;
  inflight = api
    .listHarnesses()
    .then((list) => {
      cachedProbes = list;
      return list;
    })
    .catch(() => {
      cachedProbes = cachedProbes ?? [];
      return cachedProbes;
    })
    .finally(() => {
      inflight = null;
    });
  return inflight;
}
