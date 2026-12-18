// 危险删除操作的确认弹窗入口：Sidebar 与 Toolbar 共用同一套确认文案与命令调用。
import { store } from './state.svelte';
import { confirmDialog } from './confirm.svelte';
import { shortRoomName } from './geometry';

function isRecording(): boolean {
  return store.state.recorder.state === 'recording';
}

export async function confirmDeleteRoom(roomName: string): Promise<void> {
  if (!roomName || isRecording() || store.isAnyPending('rooms.delete', 'project.delete')) return;
  const short = shortRoomName(roomName);
  await confirmDialog.ask({
    title: `删除房间「${short}」？`,
    body: '将删除该房间在当前地图全部场次里的片段文件（clips/*.mp4）和成片记录，房间恢复为「未到达」，地图/渲染顺序条不再出现。master 录像与账本保留，重新分析可恢复。',
    confirmLabel: '删除房间',
    cancelLabel: '取消',
    danger: true,
    icon: 'trash',
    onConfirm: async () => {
      const res = await store.call('rooms.delete', { room: roomName });
      if (!res.ok) return false;
      await store.refreshState();
      store.showToast('success', `已删除房间 ${short}`);
      return true;
    },
  });
}

export async function confirmDeleteMap(): Promise<void> {
  const project = store.state.project;
  const mapKey = project.map_key;
  if (!mapKey || isRecording() || store.isAnyPending('rooms.delete', 'project.delete')) return;
  const label = project.title || mapKey;
  const count = store.state.session_list.filter((s) => s.map_key === mapKey).length;
  await confirmDialog.ask({
    title: `删除地图「${label}」？`,
    body: `将删除该地图的全部输出场次（${count} 场，含 master.mkv、clips、成片、cutlist 等），不可恢复；游戏账本与录像源不受影响。`,
    confirmLabel: '删除地图',
    cancelLabel: '取消',
    danger: true,
    icon: 'trash',
    onConfirm: async () => {
      const res = await store.call('project.delete', { map_key: mapKey });
      if (!res.ok) return false;
      await store.refreshState();
      store.showToast('success', `已删除地图 ${label}`);
      return true;
    },
  });
}
