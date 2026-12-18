import type { PluginModule, PluginManifest } from '../../lib/plugins';
import * as recorder from './recorder';
import * as mapCards from './map-cards';
import * as player from './player';
import * as liveStatus from './live-status';

export interface BuiltinPluginDef {
  manifest: PluginManifest;
  module: PluginModule;
}

// 内建插件全部以「manifest + activate(ctx)」模块形态注册，与外部插件完全同构。
export const builtinPlugins: BuiltinPluginDef[] = [
  { manifest: recorder.manifest, module: { activate: recorder.activate } },
  { manifest: mapCards.manifest, module: { activate: mapCards.activate } },
  { manifest: player.manifest, module: { activate: player.activate } },
  { manifest: liveStatus.manifest, module: { activate: liveStatus.activate } },
];
