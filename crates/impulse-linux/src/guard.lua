-- Impulse's crash guard, installed by Impulse. Changes will be overwritten.
--
-- While Surround is on, normal audio is lowered to its level by a filter in front
-- of the output. If that filter goes missing, sound waits for it to come back
-- instead of going past it, which would be suddenly and dangerously loud.
--
-- Impulse lists the guarded outputs in the "default" metadata.

local lutils = require ("linking-utils")
local cutils = require ("common-utils")
local KEY = "impulse.guard"
local OWN = "impulse_"

local function guarded (name)
  local metadata = cutils.get_default_metadata_object ()
  local value = metadata and metadata:find (0, KEY)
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
    if string.sub (props ["node.name"] or "", 1, #OWN) == OWN then return end
    if not guarded (target.properties ["node.name"]) then return end
    event:set_data ("target", nil)
    event:stop_processing ()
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
    event:get_source ():call ("schedule-rescan", "linking")
  end
}:register ()

-- Lets Impulse see that the guard is in place. The metadata may be there already.
local function announce (metadata)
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
