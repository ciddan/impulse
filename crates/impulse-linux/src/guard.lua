-- Impulse's part in deciding where sound goes, installed by Impulse. Changes will
-- be overwritten.
--
-- The crash guard: while Surround is on, a filter in front of the output lowers
-- everything to the level of films. If that filter goes missing, sound waits for
-- it to come back instead of going past it, which would be suddenly and
-- dangerously loud.
--
-- Impulse lists the guarded outputs in the "default" metadata. The list is also
-- kept on disk, so that after logging in nothing is loud before Impulse has set
-- up the filters again.

local lutils = require ("linking-utils")
local cutils = require ("common-utils")
local KEY = "impulse.guard"
local OWN = "impulse_"
local EQ = "impulse_eq_"
local FILMS = "impulse_films_"

local function starts (name, prefix)
  return string.sub (name or "", 1, #prefix) == prefix
end

local state = State ("impulse-guard")
local kept = state:load ()

local function guarded (name)
  local metadata = cutils.get_default_metadata_object ()
  local value = metadata and metadata:find (0, KEY) or kept [KEY]
  local ok, list = pcall (function () return value and Json.Raw (value):parse () end)
  if ok and type (list) == "table" then
    for _, output in ipairs (list) do
      if output == name then return true end
    end
  end
  return false
end

SimpleEventHook {
  name = "linking/impulse-guard",
  after = { "linking/find-defined-target", "linking/find-filter-target",
            "linking/find-default-target", "linking/find-best-target" },
  before = "linking/prepare-link",
  interests = {
    EventInterest { Constraint { "event.type", "=", "select-target" } },
  },
  execute = function (event)
    local _, _, _, props, _, target = lutils:unwrap_select_target_event (event)
    if not target or props ["item.node.direction"] == "input" then return end
    if starts (props ["node.name"], OWN) then return end
    if not guarded (target.properties ["node.name"]) then return end
    event:set_data ("target", nil)
    event:stop_processing ()
  end
}:register ()

-- Films with more than two channels go through Surround, and from there to the
-- headphone EQ. Without an EQ on the output they are left alone.
local function channels (node)
  local most = tonumber (node.properties ["audio.channels"]) or 0
  for param in node:iterate_params ("EnumFormat") do
    local ok, format = pcall (function () return param:parse ().properties end)
    if ok and format and type (format.channels) == "number" then
      most = math.max (most, format.channels)
    end
  end
  return most
end

SimpleEventHook {
  name = "linking/impulse-films",
  after = { "linking/find-defined-target", "linking/find-filter-target",
            "linking/find-default-target", "linking/find-best-target",
            "linking/get-filter-from-target" },
  before = { "linking/impulse-guard", "linking/prepare-link" },
  interests = {
    EventInterest { Constraint { "event.type", "=", "select-target" } },
  },
  execute = function (event)
    local _, om, si, props, flags, target = lutils:unwrap_select_target_event (event)
    if not target or props ["item.node.direction"] == "input" then return end
    local through_eq = starts (target.properties ["node.name"], EQ)

    -- Surround plays as loud as stereo and counts on the EQ to lower it, so it
    -- waits for the EQ and never plays straight to an output.
    if starts (props ["node.name"], FILMS) then
      if not through_eq then
        event:set_data ("target", nil)
        event:stop_processing ()
      end
      return
    end

    if not through_eq or starts (props ["node.name"], OWN) then return end
    if props ["media.class"] ~= "Stream/Output/Audio" then return end
    if channels (si:get_associated_proxy ("node")) <= 2 then return end
    local films = om:lookup {
      type = "SiLinkable",
      Constraint { "node.name", "matches", FILMS .. "*" },
      Constraint { "media.class", "=", "Audio/Sink" },
    }
    if films then
      flags.has_node_defined_target = false
      event:set_data ("target", films)
    end
  end
}:register ()

-- Sound that waits may play again as soon as an output is no longer guarded.
SimpleEventHook {
  name = "linking/impulse-guard-changed",
  interests = {
    EventInterest {
      Constraint { "event.type", "=", "metadata-changed" },
      Constraint { "metadata.name", "=", "default" },
      Constraint { "event.subject.key", "=", KEY },
    },
  },
  execute = function (event)
    -- It has no value when WirePlumber is stopping, which isn't Impulse's doing.
    local value = event:get_subject ():find (0, KEY)
    if value and value ~= kept [KEY] then
      kept [KEY] = value
      state:save (kept)
    end
    event:get_source ():call ("schedule-rescan", "linking")
  end
}:register ()

-- Lets Impulse see that the guard is in place. The metadata may be there already.
local function announce (metadata)
  if kept [KEY] and not metadata:find (0, KEY) then
    metadata:set (0, KEY, "Spa:String:JSON", kept [KEY])
  end
  metadata:set (0, KEY .. ".version", "Spa:String", "1")
end

SimpleEventHook {
  name = "impulse-guard/announce",
  interests = {
    EventInterest {
      Constraint { "event.type", "=", "metadata-added" },
      Constraint { "metadata.name", "=", "default" },
    },
  },
  execute = function (event)
    announce (event:get_subject ())
  end
}:register ()

local present = cutils.get_default_metadata_object ()
if present then announce (present) end
