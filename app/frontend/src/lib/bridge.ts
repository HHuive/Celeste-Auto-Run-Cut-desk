// 组件 ↔ 插件内建命令之间的轻量动作桥（避免 store ↔ plugins 循环依赖）。

export interface UiActions {
  fitView?: () => void;
  zoomBy?: (factor: number) => void;
  togglePlayer?: () => void;
  stepPlayer?: (delta: number) => void;
  openExport?: () => void;
}

export const uiActions: UiActions = {};
