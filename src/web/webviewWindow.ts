// Web build: no second native window (mini player) in the browser.
export class WebviewWindow {
  constructor(_label: string, _opts?: unknown) {}
  static async getByLabel(_label: string) {
    return null;
  }
  once() {
    return Promise.resolve(() => {});
  }
  async show() {}
  async setFocus() {}
  async close() {}
}
