def singleton($name):
  if length == 1 then first else error($name + ": expected one observation") end;
def site($name):
  [$sites[] | select(.site == $name or .site == ($name + "-alias"))] | singleton($name);

def physical:
  if . >= 1073741824 and . < 1342177280 then . - 1073741824 else . end;

def in_call($start; $end):
  .core == $start.core and .instructions > $start.instructions and .instructions <= $end.instructions;

(site("fresh-body")) as $start | (site("fresh-return")) as $end |
if $end.core != $start.core or $end.instructions <= $start.instructions or any($segments[]; .violation != null)
then error("invalid fresh-attach observation") else . end |
([$segments[].context_writes[] | select(in_call($start; $end) and .size == 4)] | singleton("context publication")) as $context |
(($context.value | physical) + 496) as $address |
if (any($spec[0].write_ranges[]; . == [$address, $address + 4]) | not)
then error("the resolved context field was not watched") else . end |
([$segments[].field[] | select(in_call($start; $end) and .source == "cpu-write" and .physical == $address and .size == 4)]) as $writes |
([$writes[] | select(.value == 9)]) as $publications |
(if $lane == "control" then null
 elif $lane == "file-stock" or $lane == "nominal" then
   (if ($store | type) == "number" then $store else error("a publishing lane needs its declared store address") end)
 else error("invalid volume role") end) as $store |
if $store == null then
  if ($publications | length) != 0 or ($writes[-1].value != 0) then error("control did not omit the kind publication") else . end
else
  if ($publications | length) != 1 or $publications[0].pc != $store or $writes[-1] != $publications[0]
  then error("fresh attach did not publish kind 9 at its declared store") else . end
end |
{lane:$lane, context:$context.value, field_physical:$address, fresh_entry:$start, fresh_return:$end,
 writes:$writes, publications:($publications|length), qualified:true}
