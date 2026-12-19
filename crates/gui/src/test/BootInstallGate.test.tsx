import { act, fireEvent, render, screen } from '@testing-library/react';
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import BootInstallGate from '../components/BootInstallGate';
import { initTestI18n } from './i18n';

const { startInstallMock, listeners } = vi.hoisted(() => ({
  startInstallMock: vi.fn<() => Promise<void>>(),
  listeners: new Map<string, Array<(e: { payload: unknown }) => void>>(),
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn((event: string, cb: (e: { payload: unknown }) => void) => {
    const arr = listeners.get(event) ?? [];
    arr.push(cb);
    listeners.set(event, arr);
    return Promise.resolve(() => {
      const list = listeners.get(event);
      if (!list) return;
      const i = list.indexOf(cb);
      if (i >= 0) list.splice(i, 1);
    });
  }),
}));

vi.mock('../api/client', () => ({ api: { startInstall: startInstallMock } }));

function emit(event: string, payload: unknown) {
  act(() => {
    for (const cb of listeners.get(event) ?? []) cb({ payload });
  });
}

beforeAll(async () => {
  await initTestI18n('zh');
});

beforeEach(() => {
  vi.useFakeTimers();
  listeners.clear();
  startInstallMock.mockReset();
  startInstallMock.mockResolvedValue(undefined);
});

async function setup() {
  const onFinished = vi.fn();
  render(<BootInstallGate daemonVersion="0.7.0" onFinished={onFinished} />);
  act(() => {
    vi.advanceTimersByTime(16);
  });
  await act(async () => {});
  return { onFinished };
}

describe('BootInstallGate', () => {
  it('初始为确认态:说明文案含内嵌版本,尚未调 startInstall', async () => {
    await setup();
    expect(screen.getByTestId('boot-install-confirm')).toBeInTheDocument();
    expect(screen.getByText(/后台服务 planet-portd v0\.7\.0/)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '安装' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '暂不安装' })).toBeInTheDocument();
    expect(startInstallMock).not.toHaveBeenCalled();
  });

  it('点「安装」进入等待态并调一次 startInstall', async () => {
    await setup();
    fireEvent.click(screen.getByTestId('boot-install-start'));
    expect(screen.queryByTestId('boot-install-confirm')).not.toBeInTheDocument();
    expect(screen.getByTestId('boot-install-waiting')).toBeInTheDocument();
    expect(startInstallMock).toHaveBeenCalledTimes(1);
    // 引导门是首次安装,必须带防降级限制
    expect(startInstallMock).toHaveBeenCalledWith(false);
  });

  it('点「暂不安装」只回调 onFinished,不启动安装', async () => {
    const { onFinished } = await setup();
    fireEvent.click(screen.getByRole('button', { name: '暂不安装' }));
    expect(onFinished).toHaveBeenCalledTimes(1);
    expect(startInstallMock).not.toHaveBeenCalled();
  });

  it('install-done → onFinished', async () => {
    const { onFinished } = await setup();
    fireEvent.click(screen.getByTestId('boot-install-start'));
    emit('install-done', undefined);
    expect(onFinished).toHaveBeenCalledTimes(1);
  });

  it('install-failed → 失败态;重试回到等待态并再次 startInstall', async () => {
    await setup();
    fireEvent.click(screen.getByTestId('boot-install-start'));
    emit('install-failed', 'install-exit-nonzero');
    expect(screen.getByTestId('boot-install-failed')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重试' }));
    expect(screen.getByTestId('boot-install-waiting')).toBeInTheDocument();
    expect(startInstallMock).toHaveBeenCalledTimes(2);
  });
});
