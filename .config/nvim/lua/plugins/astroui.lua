-- AstroUI provides the basis for configuring the AstroNvim User Interface
-- Configuration documentation can be found with `:h astroui`
-- NOTE: We highly recommend setting up the Lua Language Server (`:LspInstall lua_ls`)
--       as this provides autocomplete and documentation while editing

-- Theme source, depending on the session:
--  * Hyprland + Caelestia: ~/.local/state/caelestia/scheme.json. Every Caelestia scheme exposes the
--    Catppuccin colour names (base, mantle, text, blue, ...), so Catppuccin is recoloured with the
--    active scheme and nvim matches the shell and the terminal, including wallpaper-based ones.
--  * sway: the name written by ~/dotfiles/scripts/theme-switch.sh to ~/.config/sway/.current-theme.
local home = os.getenv("HOME") or ""
local scheme_path = (os.getenv("XDG_STATE_HOME") or (home .. "/.local/state")) .. "/caelestia/scheme.json"

local PALETTE = {
  "rosewater", "flamingo", "pink", "mauve", "red", "maroon", "peach", "yellow", "green", "teal",
  "sky", "sapphire", "blue", "lavender", "text", "subtext1", "subtext0", "overlay2", "overlay1",
  "overlay0", "surface2", "surface1", "surface0", "base", "mantle", "crust",
}

local function read_scheme()
  local f = io.open(scheme_path, "r")
  if not f then return nil end
  local raw = f:read "*a"
  f:close()
  local ok, data = pcall(vim.json.decode, raw)
  if ok and type(data) == "table" and type(data.colours) == "table" then return data end
end

local function on_caelestia() return os.getenv "XDG_CURRENT_DESKTOP" == "Hyprland" and read_scheme() ~= nil end

-- Catppuccin options that recolour it with the active Caelestia scheme.
local function caelestia_opts(scheme)
  local colours = {}
  for _, name in ipairs(PALETTE) do
    if scheme.colours[name] then colours[name] = "#" .. scheme.colours[name] end
  end
  return {
    flavour = scheme.mode == "light" and "latte" or "mocha",
    transparent_background = true, -- keeps the kitty blur showing through, as polish.lua does
    color_overrides = { all = colours },
  }
end

local function system_colorscheme()
  if on_caelestia() then return "catppuccin" end
  local map = { nord = "nord", gruvbox = "gruvbox", latte = "catppuccin-latte" }
  local f = io.open(home .. "/.config/sway/.current-theme", "r")
  if not f then return "gruvbox" end
  local theme = f:read "*l"
  f:close()
  if theme then theme = theme:gsub("%s+", "") end
  return map[theme or ""] or "gruvbox"
end

---@type LazySpec
local astroui = {
  "AstroNvim/astroui",
  ---@type AstroUIOpts
  opts = {
    -- change colorscheme (follows the system theme, see system_colorscheme above)
    colorscheme = system_colorscheme(),
    -- AstroUI allows you to easily modify highlight groups easily for any and all colorschemes
    highlights = {
      init = { -- this table overrides highlights in all themes
        -- Normal = { bg = "#000000" },
      },
      astrodark = { -- a table of overrides/changes when applying the astrotheme theme
        -- Normal = { bg = "#000000" },
      },
    },
    -- Icons can be configured throughout the interface
    icons = {
      -- configure the loading of the lsp in the status line
      LSPLoading1 = "⠋",
      LSPLoading2 = "⠙",
      LSPLoading3 = "⠹",
      LSPLoading4 = "⠸",
      LSPLoading5 = "⠼",
      LSPLoading6 = "⠴",
      LSPLoading7 = "⠦",
      LSPLoading8 = "⠧",
      LSPLoading9 = "⠇",
      LSPLoading10 = "⠏",
    },
  },
}

-- Recolour Catppuccin with the Caelestia scheme, and follow scheme changes made while nvim is open.
---@type LazySpec
local catppuccin = {
  "catppuccin/nvim",
  name = "catppuccin",
  init = function()
    local last_mtime
    local function refresh(force)
      local stat = vim.uv.fs_stat(scheme_path)
      if not stat or (not force and stat.mtime.sec == last_mtime) then return end
      last_mtime = stat.mtime.sec
      local scheme = read_scheme()
      if not (scheme and os.getenv "XDG_CURRENT_DESKTOP" == "Hyprland") then return end
      local cat = require "catppuccin"
      cat.setup(vim.tbl_deep_extend("force", cat.options or {}, caelestia_opts(scheme)))
      vim.cmd.colorscheme "catppuccin"
    end
    -- AstroUI applies the colorscheme once during startup, before these options are in place,
    -- which paints the stock Catppuccin colours. Apply it again once startup has finished.
    vim.api.nvim_create_autocmd("VimEnter", {
      once = true,
      desc = "Apply the Caelestia scheme after startup",
      callback = function() vim.schedule(function() refresh(true) end) end,
    })
    vim.api.nvim_create_autocmd("FocusGained", { desc = "Follow the Caelestia scheme", callback = function() refresh() end })
    vim.api.nvim_create_user_command("SystemTheme", function() refresh(true) end, { desc = "Reapply the system (Caelestia) theme" })
  end,
  opts = function(_, opts)
    local scheme = on_caelestia() and read_scheme()
    if scheme then return vim.tbl_deep_extend("force", opts, caelestia_opts(scheme)) end
  end,
}

return { astroui, catppuccin }
