using System;
using System.Reflection;

namespace ClearCut
{
    /// <summary>
    /// Optional soft integrations with other mods, all via reflection so ClearCut has zero
    /// compile-time dependency on them and keeps working when they are absent or updated.
    /// </summary>
    internal static class SoftBridge
    {
        // ---- CollabUtils2: lobby detection --------------------------------------------
        private static bool _lobbyLookedUp;
        private static MethodInfo _isCollabLobby;

        private static void LookupLobby()
        {
            _lobbyLookedUp = true;
            try
            {
                Type t = FindType("Celeste.Mod.CollabUtils2.LobbyHelper");
                if (t == null)
                    return;
                _isCollabLobby = t.GetMethod("IsCollabLobby", BindingFlags.Public | BindingFlags.Static, null, new[] { typeof(string) }, null);
            }
            catch { }
        }

        /// <summary>True when the given area SID is a CollabUtils2 lobby. False when CollabUtils2 is absent.</summary>
        public static bool IsCollabLobby(string sid)
        {
            try
            {
                if (!_lobbyLookedUp)
                    LookupLobby();
                if (_isCollabLobby == null || string.IsNullOrEmpty(sid))
                    return false;
                object r = _isCollabLobby.Invoke(null, new object[] { sid });
                return r is bool b && b;
            }
            catch { return false; }
        }

        // ---- SpeedrunTool: savestate load detection -----------------------------------
        private static bool _srtLookedUp;
        private static double _srtNextLookupAt;
        private static PropertyInfo _srtInstanceProp;
        private static PropertyInfo _srtStateProp;
        private static string _srtPrev = "";

        private static void LookupSpeedrunTool()
        {
            _srtLookedUp = true;
            try
            {
                Type t = FindType("Celeste.Mod.SpeedrunTool.SaveLoad.StateManager");
                if (t == null)
                    return;
                _srtInstanceProp = t.GetProperty("Instance", BindingFlags.Public | BindingFlags.Static);
                _srtStateProp = t.GetProperty("State", BindingFlags.Public | BindingFlags.Instance);
                if (_srtInstanceProp == null || _srtStateProp == null)
                {
                    _srtInstanceProp = null;
                    _srtStateProp = null;
                }
            }
            catch { }
        }

        /// <summary>
        /// Poll SpeedrunTool's StateManager.State. Returns true once a load has just completed
        /// (previous state Loading/Waiting -> None).
        /// </summary>
        public static bool PollStateRestore(double nowSeconds)
        {
            try
            {
                if (!_srtLookedUp || (_srtInstanceProp == null && nowSeconds >= _srtNextLookupAt))
                {
                    _srtNextLookupAt = nowSeconds + 2.0;
                    LookupSpeedrunTool();
                }
                if (_srtInstanceProp == null || _srtStateProp == null)
                    return false;
                object inst = _srtInstanceProp.GetValue(null);
                if (inst == null)
                    return false;
                string cur = _srtStateProp.GetValue(inst)?.ToString() ?? "";
                bool completed = (_srtPrev == "Loading" || _srtPrev == "Waiting") && cur == "None";
                _srtPrev = cur;
                return completed;
            }
            catch { return false; }
        }

        private static Type FindType(string fullName)
        {
            try
            {
                foreach (var asm in AppDomain.CurrentDomain.GetAssemblies())
                {
                    Type t = asm.GetType(fullName, false, false);
                    if (t != null)
                        return t;
                }
            }
            catch { }
            return null;
        }
    }
}
