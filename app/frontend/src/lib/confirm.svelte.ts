// 全局确认弹窗状态（Svelte 5 runes，.svelte.ts）。
// App.svelte 挂载 ConfirmDialog；任意组件用 confirmDialog.ask({...}) 发起确认。

export interface ConfirmRequest {
  title: string;
  /** 正文；字符串按换行拆段，数组每项一段/行 */
  body?: string | string[];
  confirmLabel?: string;
  cancelLabel?: string;
  danger?: boolean;
  icon?: string;
  /** 确认后执行（可异步）；返回 false 保持弹窗打开（例如命令失败可重试），其余关闭。 */
  onConfirm?: () => boolean | void | Promise<boolean | void>;
}

interface ActiveConfirm extends ConfirmRequest {
  id: number;
}

class ConfirmStore {
  request = $state<ActiveConfirm | null>(null);
  busy = $state(false);
  private seq = 0;
  private resolver: ((ok: boolean) => void) | null = null;

  /** 打开确认弹窗；resolve 为 true 表示确认成功并关闭，false 表示取消或失败后放弃。 */
  ask(req: ConfirmRequest): Promise<boolean> {
    if (this.resolver) {
      const prev = this.resolver;
      this.resolver = null;
      prev(false);
    }
    this.busy = false;
    this.request = { ...req, id: ++this.seq };
    return new Promise<boolean>((resolve) => {
      this.resolver = resolve;
    });
  }

  async confirm(): Promise<void> {
    const req = this.request;
    if (!req || this.busy) return;
    if (!req.onConfirm) {
      this.close(true);
      return;
    }
    this.busy = true;
    let ok = true;
    try {
      const result = await req.onConfirm();
      if (result === false) ok = false;
    } catch {
      ok = false;
    } finally {
      if (this.request?.id === req.id) this.busy = false;
    }
    if (ok && this.request?.id === req.id) this.close(true);
  }

  cancel(): void {
    if (this.busy) return;
    this.close(false);
  }

  private close(ok: boolean): void {
    const resolve = this.resolver;
    this.resolver = null;
    this.request = null;
    this.busy = false;
    resolve?.(ok);
  }
}

export const confirmDialog = new ConfirmStore();
