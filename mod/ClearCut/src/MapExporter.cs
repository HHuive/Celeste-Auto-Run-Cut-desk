using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.Json;
using System.Text.RegularExpressions;
using Celeste;

namespace ClearCut
{
    internal static class Keys
    {
        private static readonly Regex BadChars = new Regex("[^A-Za-z0-9._-]+", RegexOptions.Compiled);

        /// <summary>Contract map_key(sid, mode): runs of disallowed chars become one '-', then "__m{mode}".</summary>
        public static string MapKey(string sid, int mode)
        {
            string safe = BadChars.Replace(sid ?? "", "-");
            return safe + "__m" + mode;
        }

        public static string SafeFileName(string name, int maxLength = 80)
        {
            string safe = BadChars.Replace(name ?? "", "_");
            if (safe.Length == 0)
                safe = "_";
            return safe.Length > maxLength ? safe.Substring(0, maxLength) : safe;
        }
    }

    /// <summary>Shared room-local coordinate normalization (clamp [-0.02, 1.02], 5 decimals).</summary>
    internal static class Coord
    {
        public static double Norm(double value, double origin, double extent)
        {
            try
            {
                if (extent <= 0)
                    return 0.0;
                double r = (value - origin) / extent;
                if (double.IsNaN(r) || double.IsInfinity(r))
                    return 0.0;
                if (r < -0.02) r = -0.02;
                else if (r > 1.02) r = 1.02;
                return Math.Round(r, 5, MidpointRounding.AwayFromZero);
            }
            catch { return 0.0; }
        }
    }

    /// <summary>
    /// Exports the currently loaded map (area + mode) to ClearCut/maps/&lt;map_key&gt;.json
    /// using the same MapData the game uses, so room coordinates always match the in-game map.
    /// </summary>
    internal static class MapExporter
    {
        private class BoundsDto
        {
            public int x { get; set; }
            public int y { get; set; }
            public int w { get; set; }
            public int h { get; set; }
        }

        private class SpawnDto
        {
            public double rx { get; set; }
            public double ry { get; set; }
        }

        private class RoomDto
        {
            public string name { get; set; }
            public BoundsDto bounds { get; set; }
            public List<SpawnDto> spawns { get; set; }
        }

        private class MapDto
        {
            public int v { get; set; } = 1;
            public string area_sid { get; set; }
            public int area_id { get; set; }
            public int mode { get; set; }
            public string title { get; set; }
            public string level_set { get; set; }
            public BoundsDto bounds { get; set; }
            public string start { get; set; }
            public List<RoomDto> rooms { get; set; }
            public int strawberries_total { get; set; }
            public string exported_iso { get; set; }
        }

        private static BoundsDto ToDto(Microsoft.Xna.Framework.Rectangle r)
        {
            return new BoundsDto { x = r.X, y = r.Y, w = r.Width, h = r.Height };
        }

        public static void Export(AreaKey area, MapData map, string title)
        {
            try
            {
                if (map == null)
                {
                    var ad0 = AreaData.Areas[area.ID];
                    map = ad0.Mode[(int)area.Mode].MapData;
                }
                if (map == null)
                    return;

                var dto = new MapDto
                {
                    v = 1,
                    area_sid = area.SID,
                    area_id = area.ID,
                    mode = (int)area.Mode,
                    title = title ?? area.SID,
                    level_set = area.LevelSet ?? "",
                    bounds = ToDto(map.Bounds),
                    start = map.StartLevel()?.Name,
                    rooms = new List<RoomDto>(),
                    strawberries_total = map.DetectedStrawberries,
                    exported_iso = DateTimeOffset.Now.ToString("yyyy-MM-ddTHH:mm:ss.fffzzz"),
                };

                if (map.Levels != null)
                {
                    foreach (var lvl in map.Levels)
                    {
                        if (lvl == null || lvl.Dummy || string.IsNullOrEmpty(lvl.Name))
                            continue;
                        var spawns = new List<SpawnDto>();
                        try
                        {
                            if (lvl.Spawns != null)
                            {
                                var b = lvl.Bounds;
                                foreach (var sp in lvl.Spawns)
                                {
                                    spawns.Add(new SpawnDto
                                    {
                                        rx = Coord.Norm(sp.X, b.X, b.Width),
                                        ry = Coord.Norm(sp.Y, b.Y, b.Height),
                                    });
                                }
                            }
                        }
                        catch { }
                        dto.rooms.Add(new RoomDto { name = lvl.Name, bounds = ToDto(lvl.Bounds), spawns = spawns });
                    }
                }

                string dir = Ledger.MapsDir;
                Directory.CreateDirectory(dir);
                string path = Path.Combine(dir, Keys.MapKey(area.SID, (int)area.Mode) + ".json");
                string tmp = path + ".tmp";
                string json = JsonSerializer.Serialize(dto);
                File.WriteAllText(tmp, json, new System.Text.UTF8Encoding(false));
                File.Move(tmp, path, overwrite: true);
            }
            catch (Exception e)
            {
                Logger.Log("ClearCut: map export failed: " + e.Message);
            }
        }
    }
}
