import { createContext, useContext, type ReactNode } from "react";

type Emit = (_flight: unknown) => Promise<"cancelled">;

const noopEmit: Emit = () => Promise.resolve("cancelled");
const LightContext = createContext<Emit>(noopEmit);

/** Myriad 2.0 极简外壳：去掉全屏光效动画图层，零额外渲染与内存开销。 */
export function LightProvider({ children }: { children: ReactNode }) {
  return <LightContext.Provider value={noopEmit}>{children}</LightContext.Provider>;
}

export function useLight(): Emit {
  return useContext(LightContext);
}
