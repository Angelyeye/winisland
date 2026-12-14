// WinIsland DSH 插件的 Web 客户端脚本。
// 设计参考：Daozai（MIT）integrations/deepseek-harness；本文件为 WinIsland 独立实现。
// 由 prepare.mjs 把下方 endpoint 占位符替换成
// http://127.0.0.1:<临时端口>/<48 位随机 hex route>。页面端只看到这个随机 route
// 与 {session, request_id}；WinIsland 的 token 永远不会到达页面。
window.__ModuleLoader__.load({
  id: '@winisland/dsh-plugin',
  factory() {
    const endpoint = '__WINISLAND_NAVIGATION_ENDPOINT__';
    return {
      inject: ['uiWorkspace', 'sessions'],
      apply(ctx) {
        // 未经过 prepare.mjs 生成时占位符仍在：保持静默，不发起任何请求。
        if (typeof endpoint !== 'string' || !endpoint.startsWith('http://127.0.0.1:')) return;
        ctx.effect(() => {
          const stop = new AbortController();
          let timer;
          const schedule = (delay) => {
            if (stop.signal.aborted) return;
            timer = window.setTimeout(poll, delay);
          };
          const poll = async () => {
            try {
              const reply = await fetch(endpoint, { cache: 'no-store', signal: stop.signal });
              if (reply.status === 200) {
                const body = await reply.json();
                const session = body?.session;
                const request_id = body?.request_id;
                if (typeof session === 'string' && typeof request_id === 'string') {
                  const snapshot = ctx.sessions?.list?.getSnapshot?.();
                  const byId = snapshot?.byId;
                  if (byId !== null && typeof byId === 'object' && Object.hasOwn(byId, session)) {
                    ctx.uiWorkspace.openSession(session);
                    try { window.focus?.(); } catch { /* 窗口前置由系统策略决定 */ }
                    // 只在确实切换了会话后才确认；ack 失败时待处理目标会在 relay 内过期，
                    // 下次 GET 会再次拿到同一目标并重试。
                    await fetch(endpoint, {
                      method: 'POST',
                      headers: { 'content-type': 'application/json' },
                      body: JSON.stringify({ request_id, opened: true }),
                      signal: stop.signal,
                    });
                  }
                }
              }
            } catch {
              /* relay 未启动、页面正在关闭或请求被取消：稍后重试。 */
            }
            schedule(450);
          };
          schedule(0);
          return () => {
            stop.abort();
            window.clearTimeout(timer);
          };
        }, 'WinIsland: 打开原会话');
      },
    };
  },
});
