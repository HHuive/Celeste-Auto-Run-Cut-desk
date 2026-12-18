extern alias mm;
using System;
using System.Collections.Generic;
using System.Diagnostics;
using Celeste;
using Celeste.Mod;
using Microsoft.Xna.Framework;
using Monocle;
using MMEverest = mm::Celeste.Mod.Everest;
using MMEverestModule = mm::Celeste.Mod.EverestModule;

namespace ClearCut
{
    /// <summary>
    /// ClearCut: a pure observer mod. It only watches the game and writes a timestamped
    /// ledger (events.jsonl) plus the current map layout (map.json); it never changes
    /// gameplay, never touches OBS and never blocks. Every handler swallows exceptions.
    /// </summary>
    public class ClearCutModule : MMEverestModule
    {
        public const string Version = "0.1.0";
        public static ClearCutModule Instance;

        private readonly Stopwatch _clock = Stopwatch.StartNew();

        // Tracked game state
        private Session _lastSession;
        private string _lastAreaSid = "";
        private string _lastRoom = "";
        private int _lastMode = -1;
        private bool _inHub;
        private bool _awaitingHubAfterComplete;
        private bool _mapExitPending;      // map_exit 之后正前往 Overworld/lobby，用来补发 back_to_overworld
        private bool _restartPending;      // 暂停菜单「重开区域」：同一张图继续录，不产生 map_exit/map_enter
        private string _restartAreaSid = "";
        private int _restartMode = -1;
        private string _restartKind = "";
        private string _pendingTransitionKind = "";
        private string _pendingTransitionTo = "";

        private bool _hooked;
        private double _nextHeartbeatAt;
        private double _nextSrtPollAt;

        // RespawnPoint tracking (respawn_point events)
        private string _respawnRoom = "";   // room whose respawn_point has been emitted (separate from _lastRoom)
        private bool _hasSpawnPt;
        private bool _spawnEnterEmitted;
        private Vector2 _lastSpawnPt;

        public override void Load()
        {
            Instance = this;
            try
            {
                Ledger.Initialize();
                Hook();
                Ledger.Emit("game_start", Ledger.F("version", Version, "game_start_ms", DateTimeOffset.Now.ToUnixTimeMilliseconds()));
                Logger.Log("Celeste Auto Run Cut desk " + Version + " loaded. Ledger dir: " + Ledger.LedgerRoot);
            }
            catch (Exception e)
            {
                Logger.Log("ClearCut: Load failed: " + e);
            }
        }

        public override void Unload()
        {
            try
            {
                Unhook();
                Ledger.Close();
            }
            catch (Exception e)
            {
                Logger.Log("ClearCut: Unload failed: " + e.Message);
            }
            Instance = null;
        }

        private void Hook()
        {
            if (_hooked)
                return;
            _hooked = true;
            MMEverest.Events.Level.OnLoadLevel += HandleLoadLevel;
            MMEverest.Events.Level.OnTransitionTo += HandleTransitionTo;
            MMEverest.Events.Level.OnComplete += HandleComplete;
            MMEverest.Events.Level.OnExit += HandleExit;
            MMEverest.Events.Level.OnBeforeUpdate += HandleBeforeUpdate;
            MMEverest.Events.Celeste.OnSceneTransition += HandleSceneTransition;
            On.Celeste.Player.Die += HandlePlayerDie;
            On.Celeste.Strawberry.OnCollect += HandleStrawberryCollect;
        }

        private void Unhook()
        {
            if (!_hooked)
                return;
            _hooked = false;
            try
            {
                MMEverest.Events.Level.OnLoadLevel -= HandleLoadLevel;
                MMEverest.Events.Level.OnTransitionTo -= HandleTransitionTo;
                MMEverest.Events.Level.OnComplete -= HandleComplete;
                MMEverest.Events.Level.OnExit -= HandleExit;
                MMEverest.Events.Level.OnBeforeUpdate -= HandleBeforeUpdate;
                MMEverest.Events.Celeste.OnSceneTransition -= HandleSceneTransition;
                On.Celeste.Player.Die -= HandlePlayerDie;
                On.Celeste.Strawberry.OnCollect -= HandleStrawberryCollect;
            }
            catch { }
        }

        private static int FindNearestSpawnIndex(Session s, Vector2 pt)
        {
            try
            {
                var spawns = s?.LevelData?.Spawns;
                if (spawns == null || spawns.Count == 0)
                    return -1;
                int best = -1;
                float bestD2 = float.MaxValue;
                for (int i = 0; i < spawns.Count; i++)
                {
                    float d2 = Vector2.DistanceSquared(spawns[i], pt);
                    if (d2 < bestD2)
                    {
                        bestD2 = d2;
                        best = i;
                    }
                }
                if (best < 0 || bestD2 > 0.25f)
                    return -1;
                return best;
            }
            catch { return -1; }
        }

        private void ClearSpawnTracking()
        {
            _respawnRoom = "";
            _hasSpawnPt = false;
            _lastSpawnPt = default(Vector2);
            _spawnEnterEmitted = false;
        }

        private void ClearPendingTransition()
        {
            _pendingTransitionKind = "";
            _pendingTransitionTo = "";
        }

        private static void AddPlayerPosFields(Level level, Dictionary<string, object> fields)
        {
            try
            {
                Player local = level?.Tracker?.GetEntity<Player>();
                if (local == null)
                    return;
                fields["px"] = (double)local.Position.X;
                fields["py"] = (double)local.Position.Y;
                Rectangle b = level.Bounds;
                fields["prx"] = Coord.Norm(local.Position.X, b.X, b.Width);
                fields["pry"] = Coord.Norm(local.Position.Y, b.Y, b.Height);
            }
            catch { }
        }

        private static Dictionary<string, object> BuildProgressResetFields(Level level, Session s, string sid, string room, string reason)
        {
            var fields = Ledger.F("area_sid", sid, "room", room, "reason", reason);
            try
            {
                if (s != null && s.RespawnPoint.HasValue)
                {
                    Vector2 pt = s.RespawnPoint.Value;
                    Rectangle b = level != null ? level.Bounds : default(Rectangle);
                    fields["idx"] = FindNearestSpawnIndex(s, pt);
                    fields["x"] = (double)pt.X;
                    fields["y"] = (double)pt.Y;
                    fields["rx"] = Coord.Norm(pt.X, b.X, b.Width);
                    fields["ry"] = Coord.Norm(pt.Y, b.Y, b.Height);
                }
            }
            catch { }
            return fields;
        }

        private void SyncSpawnTrackingAfterReset(Level level, string room)
        {
            try
            {
                Session s = level?.Session;
                if (s != null && s.RespawnPoint.HasValue)
                {
                    _lastSpawnPt = s.RespawnPoint.Value;
                    _hasSpawnPt = true;
                    _respawnRoom = room ?? _lastRoom ?? "";
                    _spawnEnterEmitted = true;
                }
                else
                {
                    ClearSpawnTracking();
                }
            }
            catch { ClearSpawnTracking(); }
        }

        private void PollRespawnPoint(Level level)
        {
            if (_inHub || level == null)
                return;
            Session s = level.Session;
            if (s == null || level.Transitioning)
                return;
            string room = s.Level ?? "";
            if (room != _lastRoom)
                return;
            if (!s.RespawnPoint.HasValue)
                return;
            Vector2 pt = s.RespawnPoint.Value;
            if (_hasSpawnPt && Vector2.Distance(pt, _lastSpawnPt) <= 0.5f)
                return;

            string kind = _spawnEnterEmitted ? "checkpoint" : "enter";
            string sid = s.Area.SID ?? _lastAreaSid;
            Rectangle b = level.Bounds;
            var fields = Ledger.F(
                "area_sid", sid,
                "room", room,
                "kind", kind,
                "idx", FindNearestSpawnIndex(s, pt),
                "x", (double)pt.X,
                "y", (double)pt.Y,
                "rx", Coord.Norm(pt.X, b.X, b.Width),
                "ry", Coord.Norm(pt.Y, b.Y, b.Height));
            AddPlayerPosFields(level, fields);
            Ledger.Emit("respawn_point", fields);
            _lastSpawnPt = pt;
            _hasSpawnPt = true;
            _respawnRoom = room;
            _spawnEnterEmitted = true;
        }

        private static string SafeTitle(AreaKey area, string fallback)
        {
            try
            {
                var ad = AreaData.Areas[area.ID];
                if (ad != null && !string.IsNullOrEmpty(ad.Name))
                    return ad.Name;
            }
            catch { }
            return fallback ?? area.SID ?? "";
        }

        // -------------------------------------------------------------------------------
        // Room / map load: the single source of truth for room & map transitions.
        // Every room entry (transition, respawn, teleport, savestate, chapter start) ends
        // up here, except SpeedrunTool's in-place savestate load (handled by state poll).
        // -------------------------------------------------------------------------------
        private void HandleLoadLevel(Level level, Player.IntroTypes intro, bool isFromLoader)
        {
            try
            {
                var s = level?.Session;
                if (s == null)
                    return;
                AreaKey area = s.Area;
                string sid = area.SID ?? "";
                int mode = (int)area.Mode;
                string room = s.Level ?? "";
                if (string.IsNullOrEmpty(room) && s.LevelData != null)
                    room = s.LevelData.Name ?? "";
                string title = SafeTitle(area, sid);

                bool newSession = !ReferenceEquals(s, _lastSession) || sid != _lastAreaSid || mode != _lastMode;

                if (newSession)
                {
                    // 暂停菜单「重开区域」/ 金草莓重开：游戏新建 Session 并回到章首/检查点，但仍是同一张图同一场录制。
                    if (_restartPending && sid == _restartAreaSid && mode == _restartMode)
                    {
                        string rkind = string.IsNullOrEmpty(_restartKind) ? "restart" : _restartKind;
                        _restartPending = false;
                        _restartKind = "";
                        ClearPendingTransition();
                        _lastSession = s;
                        _lastAreaSid = sid;
                        _lastMode = mode;
                        _lastRoom = room;
                        ClearSpawnTracking();
                        try { MapExporter.Export(area, s.MapData, title); }
                        catch (Exception e) { Logger.Log("ClearCut: export map failed: " + e.Message); }
                        Ledger.Emit("progress_reset", BuildProgressResetFields(level, s, sid, room, rkind));
                        Ledger.Emit("room_enter", Ledger.F("area_sid", sid, "room", room, "hub", false, "kind", "respawn"));
                        Ledger.Emit("attempt_start", Ledger.F("room", room, "kind", "respawn"));
                        return;
                    }
                    _restartPending = false;
                    _restartKind = "";
                    ClearPendingTransition();
                    _lastSession = s;
                    _lastAreaSid = sid;
                    _lastMode = mode;
                    _lastRoom = room;
                    ClearSpawnTracking();

                    try { MapExporter.Export(area, s.MapData, title); }
                    catch (Exception e) { Logger.Log("ClearCut: export map failed: " + e.Message); }

                    bool isLobby = SoftBridge.IsCollabLobby(sid);

                    if (isLobby || _awaitingHubAfterComplete)
                    {
                        _inHub = true;
                        _awaitingHubAfterComplete = false;
                        _mapExitPending = false;
                        string hubKind = isLobby ? "collab_lobby" : "after_complete";
                        Ledger.Emit("hub_enter", Ledger.F(
                            "area_sid", sid, "area_id", area.ID, "mode", mode, "title", title, "room", room, "hub_kind", hubKind));
                        Ledger.Emit("room_enter", Ledger.F(
                            "area_sid", sid, "room", room, "hub", true, "kind", "normal"));
                    }
                    else
                    {
                        _inHub = false;
                        _mapExitPending = false;
                        _awaitingHubAfterComplete = false;
                        Ledger.Emit("map_enter", Ledger.F(
                            "area_sid", sid, "area_id", area.ID, "mode", mode, "title", title, "room", room, "kind", "enter"));
                        Ledger.Emit("room_enter", Ledger.F(
                            "area_sid", sid, "room", room, "hub", false, "kind", "normal"));
                        Ledger.Emit("attempt_start", Ledger.F("room", room, "kind", "enter"));
                    }
                    return;
                }

                // Same Session object.
                bool sameRoom = room == _lastRoom;

                if (_inHub)
                {
                    if (!sameRoom)
                    {
                        _lastRoom = room;
                        ClearSpawnTracking();
                        Ledger.Emit("room_enter", Ledger.F("area_sid", sid, "room", room, "hub", true, "kind", "normal"));
                    }
                    ClearPendingTransition();
                    return;
                }

                if (!sameRoom)
                {
                    bool normalTransition = (_pendingTransitionKind == "clear" && _pendingTransitionTo == room)
                        || _pendingTransitionKind == "warp";
                    if (!normalTransition)
                    {
                        Ledger.Emit("room_teleport", Ledger.F(
                            "area_sid", sid, "from", _lastRoom, "to", room, "reason", "teleport"));
                    }
                    ClearPendingTransition();
                    _lastRoom = room;
                    ClearSpawnTracking();
                    Ledger.Emit("room_enter", Ledger.F("area_sid", sid, "room", room, "hub", false, "kind", "normal"));
                    Ledger.Emit("attempt_start", Ledger.F("room", room, "kind", "enter"));
                }
                else if (intro == Player.IntroTypes.Respawn)
                {
                    ClearPendingTransition();
                    Ledger.Emit("attempt_start", Ledger.F("room", room, "kind", "respawn"));
                }
                else
                {
                    ClearPendingTransition();
                }
            }
            catch (Exception e)
            {
                Logger.Log("ClearCut: HandleLoadLevel error: " + e.Message);
            }
        }

        private void HandleTransitionTo(Level level, LevelData next, Vector2 direction)
        {
            try
            {
                if (level == null || next == null || _inHub)
                    return;
                string sid = level.Session?.Area.SID ?? _lastAreaSid;
                string from = _lastRoom;
                if (direction != Vector2.Zero)
                {
                    int dx = Math.Sign(direction.X);
                    int dy = Math.Sign(direction.Y);
                    var fields = Ledger.F(
                        "area_sid", sid, "from", from, "to", next.Name ?? "", "dir", new[] { dx, dy });
                    AddPlayerPosFields(level, fields);
                    Ledger.Emit("room_clear", fields);
                    _pendingTransitionKind = "clear";
                }
                else
                {
                    Ledger.Emit("warp", Ledger.F(
                        "area_sid", sid, "from", from, "to", next.Name ?? "", "dir", new[] { 0, 0 }, "reason", "zero_dir"));
                    _pendingTransitionKind = "warp";
                }
                _pendingTransitionTo = next.Name ?? "";
            }
            catch (Exception e)
            {
                Logger.Log("ClearCut: HandleTransitionTo error: " + e.Message);
            }
        }

        private void HandleComplete(Level level)
        {
            try
            {
                if (level == null || _inHub)
                    return;
                string sid = level.Session?.Area.SID ?? _lastAreaSid;
                Ledger.Emit("map_complete", Ledger.F("area_sid", sid, "room", _lastRoom));
            }
            catch (Exception e)
            {
                Logger.Log("ClearCut: HandleComplete error: " + e.Message);
            }
        }

        private void HandleExit(Level level, LevelExit exit, LevelExit.Mode mode, Session session, HiresSnow snow)
        {
            try
            {
                if (_inHub)
                    return;
                LevelExit.Mode m = mode;
                if (m == LevelExit.Mode.Restart || m == LevelExit.Mode.GoldenBerryRestart)
                {
                    // 重开区域 / 金草莓死亡重开：只是重置进度继续同一张图的录制，不算离开地图。
                    _restartPending = true;
                    _restartKind = (m == LevelExit.Mode.GoldenBerryRestart) ? "golden" : "restart";
                    _restartAreaSid = session?.Area.SID ?? _lastAreaSid;
                    _restartMode = (int)(session?.Area.Mode ?? AreaMode.Normal);
                    ClearPendingTransition();
                    return;
                }
                string reason = (m == LevelExit.Mode.Completed || m == LevelExit.Mode.CompletedInterlude)
                    ? "complete" : "abandon";
                string sid = session?.Area.SID ?? _lastAreaSid;
                Ledger.Emit("map_exit", Ledger.F(
                    "area_sid", sid, "room", _lastRoom, "reason", reason, "mode", m.ToString()));
                _mapExitPending = true;
                if (reason == "complete")
                    _awaitingHubAfterComplete = true;
            }
            catch (Exception e)
            {
                Logger.Log("ClearCut: HandleExit error: " + e.Message);
            }
        }

        private void HandleSceneTransition(Scene last, Scene next)
        {
            try
            {
                if (next is Overworld)
                {
                    // 原版回选关/回主菜单的路径：Level/LevelExit/OverworldLoader/AreaComplete -> Overworld。
                    bool fromMapFlow = _mapExitPending || last is Level || last is LevelExit
                        || last is OverworldLoader || last is AreaComplete;
                    if (fromMapFlow && !_inHub)
                    {
                        Ledger.Emit("back_to_overworld", Ledger.F());
                    }
                    _mapExitPending = false;
                    _awaitingHubAfterComplete = false;
                    _inHub = false;
                    _restartPending = false;
                    _restartKind = "";
                }
            }
            catch (Exception e)
            {
                Logger.Log("ClearCut: HandleSceneTransition error: " + e.Message);
            }
        }

        private static PlayerDeadBody HandlePlayerDie(On.Celeste.Player.orig_Die orig, Player self,
            Vector2 direction, bool evenIfInvincible, bool registerDeathInStats)
        {
            PlayerDeadBody body = orig(self, direction, evenIfInvincible, registerDeathInStats);
            try
            {
                var m = Instance;
                if (m != null && body != null && !m._inHub && self != null)
                {
                    var level = self.Scene as Level;
                    if (level != null)
                    {
                        Player local = level.Tracker?.GetEntity<Player>();
                        if (local != null && ReferenceEquals(local, self))
                        {
                            Ledger.Emit("death", Ledger.F(
                                "room", m._lastRoom, "area_sid", level.Session?.Area.SID ?? m._lastAreaSid));
                        }
                    }
                }
            }
            catch (Exception e)
            {
                Logger.Log("ClearCut: death hook error: " + e.Message);
            }
            return body;
        }

        /// <summary>草莓一被收集就永久记入 Session/SaveData（死了也不回滚），所以独立于过关记录。</summary>
        private static void HandleStrawberryCollect(On.Celeste.Strawberry.orig_OnCollect orig, Strawberry self)
        {
            orig(self);
            try
            {
                var m = Instance;
                if (m == null || self == null || m._inHub)
                    return;
                var level = self.Scene as Level;
                if (level == null)
                    return;
                string sid = level.Session?.Area.SID ?? m._lastAreaSid ?? "";
                string room = level.Session?.Level ?? m._lastRoom ?? "";
                Ledger.Emit("strawberry", Ledger.F(
                    "area_sid", sid,
                    "room", room,
                    "entity_room", self.ID.Level ?? "",
                    "id", self.ID.ID,
                    "golden", self.Golden,
                    "winged", self.Winged,
                    "moon", self.Moon));
            }
            catch (Exception e)
            {
                Logger.Log("ClearCut: strawberry hook error: " + e.Message);
            }
        }

        private void HandleBeforeUpdate(Level level)
        {
            try
            {
                double now = _clock.Elapsed.TotalSeconds;

                if (now >= _nextHeartbeatAt)
                {
                    _nextHeartbeatAt = now + 5.0;
                    Ledger.Emit("heartbeat", Ledger.F("room", _lastRoom, "hub", _inHub));
                }

                if (now >= _nextSrtPollAt)
                {
                    _nextSrtPollAt = now + 0.1;
                    if (SoftBridge.PollStateRestore(now) && !_inHub)
                    {
                        string sid = level?.Session?.Area.SID ?? _lastAreaSid;
                        string actual = level?.Session?.Level ?? _lastRoom;
                        Ledger.Emit("progress_reset", BuildProgressResetFields(level, level?.Session, sid, actual, "state_restore"));
                        Ledger.Emit("state_restore", Ledger.F("room", actual, "source", "speedruntool"));
                        if (actual != _lastRoom)
                        {
                            _lastRoom = actual;
                            Ledger.Emit("room_enter", Ledger.F("area_sid", sid, "room", actual, "hub", false, "kind", "restore"));
                        }
                        SyncSpawnTrackingAfterReset(level, actual);
                        ClearPendingTransition();
                    }
                }

                PollRespawnPoint(level);
            }
            catch (Exception e)
            {
                Logger.Log("ClearCut: update error: " + e.Message);
            }
        }
    }
}
