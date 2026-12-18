using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Text.Json;

namespace ClearCut
{
    /// <summary>
    /// Append-only JSONL ledger writer. The only output channel of ClearCut mod.
    /// Every line is flushed immediately; a crash loses at most the line being written.
    /// All methods swallow their own exceptions: the mod must never disturb gameplay.
    /// </summary>
    internal static class Ledger
    {
        private static readonly object Gate = new object();
        private static StreamWriter _writer;
        private static string _filePath;
        private static long _seq;
        private static readonly Stopwatch Clock = Stopwatch.StartNew();
        private static readonly DateTimeOffset ProcessStart = DateTimeOffset.Now;
        private static int _pid;
        private static bool _broken;

        public static string LedgerRoot { get; private set; }
        public static string EventsDir => Path.Combine(LedgerRoot, "events");
        public static string MapsDir => Path.Combine(LedgerRoot, "maps");

        public static void Initialize()
        {
            try
            {
                string baseDir = Path.GetDirectoryName(typeof(Celeste.Level).Assembly.Location);
                if (string.IsNullOrEmpty(baseDir))
                    baseDir = AppDomain.CurrentDomain.BaseDirectory;
                LedgerRoot = Path.Combine(baseDir, "ClearCut");
                Directory.CreateDirectory(EventsDir);
                Directory.CreateDirectory(MapsDir);

                _pid = Environment.ProcessId;
                string stamp = ProcessStart.ToString("yyyyMMdd-HHmmss");
                _filePath = Path.Combine(EventsDir, $"events_{stamp}.jsonl");
                // One file per game launch: never append to an existing ledger.
                int n = 1;
                while (File.Exists(_filePath))
                {
                    _filePath = Path.Combine(EventsDir, $"events_{stamp}-{n}.jsonl");
                    n++;
                }
                var fs = new FileStream(_filePath, FileMode.CreateNew, FileAccess.Write, FileShare.ReadWrite);
                _writer = new StreamWriter(fs, new System.Text.UTF8Encoding(false)) { AutoFlush = true };
                _broken = false;
            }
            catch (Exception e)
            {
                _broken = true;
                Logger.Log("ClearCut: failed to initialize ledger: " + e);
            }
        }

        public static void Emit(string type, Dictionary<string, object> fields = null)
        {
            try
            {
                if (_broken)
                    return;
                lock (Gate)
                {
                    if (_writer == null)
                        return;
                    var now = DateTimeOffset.Now;
                    _seq++;
                    var line = new Dictionary<string, object>
                    {
                        ["v"] = 1,
                        ["seq"] = _seq,
                        ["ts"] = now.ToUnixTimeMilliseconds(),
                        ["iso"] = now.ToString("yyyy-MM-ddTHH:mm:ss.fffzzz"),
                        ["mono"] = Clock.ElapsedMilliseconds,
                        ["pid"] = _pid,
                        ["type"] = type,
                    };
                    if (fields != null)
                    {
                        foreach (var kv in fields)
                            line[kv.Key] = kv.Value;
                    }
                    _writer.WriteLine(JsonSerializer.Serialize(line));
                    _writer.Flush();
                }
            }
            catch (Exception e)
            {
                // Swallow; log once to the game log only (not into the ledger).
                Logger.Log("ClearCut: ledger write failed: " + e.Message);
            }
        }

        public static void Close()
        {
            try
            {
                lock (Gate)
                {
                    _writer?.Flush();
                    _writer?.Dispose();
                    _writer = null;
                }
            }
            catch { }
        }

        public static Dictionary<string, object> F(params object[] kv)
        {
            var d = new Dictionary<string, object>();
            for (int i = 0; i + 1 < kv.Length; i += 2)
                d[(string)kv[i]] = kv[i + 1];
            return d;
        }
    }

    internal static class Logger
    {
        public static void Log(string message)
        {
            try { Console.WriteLine("[ClearCut] " + message); } catch { }
            try { System.Diagnostics.Debug.WriteLine("[ClearCut] " + message); } catch { }
        }
    }
}
