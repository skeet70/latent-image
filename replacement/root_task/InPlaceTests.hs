module Main (main) where

import qualified ArmElf as E
import Control.Monad (unless)
import Data.Bits (shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.List (isInfixOf, sort)
import Data.Word (Word32)
import Replacement.RootTask.AddressNames (readLink)
import Replacement.RootTask.InPlace
import Replacement.RootTask.NandGuards (Change (..))
import qualified Replacement.RootTask.CardWriterStack as CardWriter
import Replacement.RootTask.TaskStack
import System.Environment (getArgs)

check :: String -> Bool -> IO ()
check name ok = unless ok (ioError (userError name))

code :: [Word32] -> B.ByteString
code = B.pack . concatMap (\w -> [fromIntegral (w `shiftR` s) | s <- [0, 8, 16, 24]])

nop, panicSvc, yield, load, ret, self, back1, back2, selfNe, forward :: Word32
nop = 0xe320f000
panicSvc = 0xef57544e
yield = 0xe320f001
load = 0xe5930000
ret = 0xe12fff1e
self = 0xeafffffe
back1 = 0xeafffffd
back2 = 0xeafffffc
selfNe = 0x1afffffe
forward = 0xea000000

linkSpins :: FilePath -> IO [Word32]
linkSpins path = do
  bytes <- B.readFile path
  elf <- parsed path
  pure (sort (concat [ spins (E.sectionAddress s) (B.take (fromIntegral (E.sectionSize s)) (B.drop (fromIntegral (E.sectionOffset s)) bytes))
    | s <- E.elfSections elf, E.sectionAllocated s, E.sectionExecutable s, E.sectionSize s > 0 ]))

parsed :: FilePath -> IO E.Elf
parsed path = B.readFile path >>= either fail pure . E.parseElf

inside :: Word32 -> Bool
inside at = any (\(low, high) -> low <= at && at < high) settingsExtents

-- | The link lies inside the stock extents, and it spins only in the two functions the stage turns into numbered stops.
settingsLink :: FilePath -> IO ()
settingsLink path = do
  elf <- parsed path
  let sections = [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0]
      stopped at = or [ any (`isInfixOf` E.symbolName symbol) ["rust_begin_unwind", "contract_violation"]
        | symbol <- E.elfSymbols elf, E.symbolValue symbol <= at, at < E.symbolValue symbol + E.symbolSize symbol ]
  check (path ++ " leaves the settings extents") (and [inside (E.sectionAddress s) && inside (E.sectionAddress s + E.sectionSize s - 1) | s <- sections])
  found <- linkSpins path
  check (path ++ " spins outside its panic and contract stops: " ++ show found) (all stopped found)

-- | Where stock's callers enter the record store.
recordEntries :: [Word32]
recordEntries = [0x6ac2b4, 0x6ac328, 0x6ac478, 0x6ac4c8, 0x6ac7d4, 0x6ac984, 0x6acab8, 0x6acda0, 0x6ae0fc]

main :: IO ()
main = do
  check "a branch to itself spins" (spins 0x100 (code [ret, self]) == [0x104])
  check "a conditional branch to itself spins" (spins 0 (code [selfNe]) == [0])
  check "loops of hints spin" (spins 0 (code [yield, back1, nop, yield, back2]) == [4, 16])
  check "a loop that loads does not spin" (null (spins 0 (code [load, back1, yield, load, back2])))
  check "a forward branch and one before the code do not spin" (null (spins 0 (code [forward, back2, ret])))

  let stock = code [1, 2, 3, 4]
      owned = code [1, ret, 3, load]
      boot = code [9, 9] <> stock <> code [9]
      place = placeOver [Placed 8 stock owned]
  changes <- either fail pure (place boot)
  check "only differing words change" (changes == [Change 12 2 ret, Change 20 4 load])
  check "the changes give the owned bytes and leave the rest"
    (applyChanges boot changes == code [9, 9] <> owned <> code [9])
  check "a parent that is not stock is refused" (isLeft (place (code [9, 9, 1, 2, 7, 4, 9])))
  check "owned code that spins is refused" (isLeft (placeOver [Placed 8 stock (code [1, 2, 3, self])] boot))

  let pieces = trapsOver [(0x100, code [1 .. 8]), (0x200, code [9 .. 12])]
      trapped = map (\(Placed start held new) -> (start, held, new)) <$> pieces "# start end\n0x104 0x10c\n0x200 0x204\n"
  check "traps cover each piece and nothing else" (trapped == Right [(0x104, code [2, 3], code [0xe7f0def0, 0xe7f0def0]), (0x200, code [9], code [0xe7f0def0])])
  check "pieces that overlap, descend, lie across an image's end or are not whole words are refused"
    (all (isLeft . pieces) ["0x104 0x10c\n0x108 0x110", "0x200 0x204\n0x104 0x108", "0x11c 0x124", "0x105 0x10c", "0x104 0x104", ""])
  check "a piece that already holds other code is refused" (isLeft (pieces "0x104 0x108" >>= (`placeOver` (B.replicate 0x100 0 <> code [1, 7]))))

  let service = code [0xe92d4800, 0xe1a0b00d, yield, back1, self, 5, 6, 7]
      stopped = applyChanges service . concat <$> mapM (serviceStops 20 service) (spins 0 service)
  check "both service spins become unit 3 panics at their lines"
    (stopped == Right (code [0xe3a01007, 0xe3a00003, 0xef57544e, back1, 0xeaffffff, 0xe3a010ed, 0xe3a00003, 0xef57544e]))
  check "another spin is refused" (isLeft (serviceStops 20 (code [load, nop, yield, back1]) 12))

  let unit = Unit {unitImage = Image4, unitCode = [(0x61c408, 0x61c418)], unitState = [(0x900000, 0x900010)], unitEntries = [0x61c408], unitShares = [], unitGuarded = [], unitReliesOn = [], unitPointers = [], unitTables = [], unitNumbers = [], unitExcludes = [Branch 0xaf0000 (0xaf0100, 0xaf0200) "stops"], unitStack = []}
      image4 = code [9, 9, 1, 2, 3, 4, 9]
      section kind flags at offset size = E.Section "s" kind flags at offset size
      linked sections = E.Elf 0 sections [] [] (code [ret, load, panicSvc, self])
      text at size = section 1 6 at 0 size
      ownedOf elf' = concatMap (\(Placed _ _ bytes) -> [bytes]) <$> unitPlaced unit image4 elf'
  check "a link is placed with traps where it leaves words" (ownedOf (linked [text 0x61c408 8, section 8 3 0x900000 0 16]) == Right [code [ret, load, 0xe7f0def0, 0xe7f0def0]])
  check "a section past the unit's code is refused" (isLeft (ownedOf (linked [text 0x61c40c 16])))
  check "state outside the retired RAM is refused" (isLeft (ownedOf (linked [text 0x61c408 8, section 8 3 0x900008 0 16])))
  check "state with initial values is refused" (isLeft (ownedOf (linked [text 0x61c408 8, section 1 3 0x900000 0 16])))
  check "a link without an entry is refused" (isLeft (ownedOf (linked [text 0x61c40c 8])))
  let image5 = code [9, 9, 1, 2, 3, 4, 9]
      placed5 = unitPlaced unit {unitImage = Image5, unitCode = [(0xbf1a08, 0xbf1a18)], unitEntries = [0xbf1a08]} image5 (linked [text 0xbf1a08 8])
  check "a unit of image 5 takes that image's stock" ([(at, held) | Placed at held _ <- either (const []) id placed5] == [(0xbf1a08, code [1, 2, 3, 4])])
  let guarded = unit {unitGuarded = [Change 0x61c40c 2 7]}
      bootWith word = B.replicate 0x61c400 0 <> code [9, 9, 1, word, 3, 4, 9]
      publish word = unitPlaced guarded image4 (linked [text 0x61c408 8]) >>= (`placeOver` bootWith word)
  check "a guard's word is replaced with the unit's code" (publish 7 == Right [Change 0x61c408 1 ret, Change 0x61c40c 7 load, Change 0x61c410 3 0xe7f0def0, Change 0x61c414 4 0xe7f0def0])
  check "a parent without the guard is refused" (isLeft (publish 2) && isLeft (unitHeldStock guarded image4 (bootWith 2)))
  let framed = (linked [text 0x61c408 8]) {E.elfBytes = code [0xe92d4010, 0xe8bd8010], E.elfSymbols = [E.Symbol "entry" 0x61c408 8 E.FunctionSymbol (E.InSection 0)]}
      limitedTo most = unit {unitStack = [StackLimit [0x61c408] most]}
  check "an entry that takes more stack than its limit is found" ([overLimit (limitedTo most) framed | most <- [8, 7]] == [Right [], Right [(0x61c408, 8)]])
  check "a limit on an entry the link does not name is refused" (isLeft (overLimit (limitedTo 8) framed {E.elfSymbols = []}))
  let relying = unit {unitReliesOn = [(0x61c418, 0x61c41c)]}
      base = B.replicate 0x61c400 0 <> code [9, 9, 1, 2, 3, 4]
  check "a unit's stock surroundings are held" (unitHeldStock relying image4 (base <> code [9]) == Right () && isLeft (unitHeldStock relying image4 (base <> code [8])))
  let wide = base <> B.replicate (0x1500000 - B.length base) 0
      naming at word = applyChanges wide [Change at 0 word]
  check "a pointer past the entries is found and a declared one passes"
    ( map (strayPointers unit []) [naming 0xaf0000 0x61c40c, naming 0xaf0000 0x61c408, naming 0xaf0000 0x61c40e] == [[(0xaf0000, 0x61c40c)], [], []]
      && null (strayPointers unit {unitPointers = [(0xaf0000, 0x61c40c)]} [] (naming 0xaf0000 0x61c40c))
      && map (\extent -> length (strayPointers unit {unitTables = [extent]} [] (naming 0xaf0000 0x61c40c))) [(0xaf0000, 0xaf0004), (0xaf0004, 0xaf0010)] == [0, 1] )
  let table = readLink (E.Elf 0 [E.Section "s" 1 2 0xaf0000 0 4] [] [] (code [0x61c40c]))
      numbered links = strayPointers unit {unitNumbers = [0x61c40c]} links (naming 0xaf0000 0x61c40c)
  check "a number passes in the data of an owned link alone" (null (numbered [table]) && numbered [] == [(0xaf0000, 0x61c40c)])
  check "a branch past the entries is found and a declared one passes"
    ( map (strayBranches unit []) [naming 0xaf0000 0xeaecb101, naming 0xaf0000 0xeaecb100] == [[(0xaf0000, 0x61c40c)], []]
      && null (strayBranches unit {unitPointers = [(0xaf0000, 0x61c40c)]} [] (naming 0xaf0000 0xeaecb101)) )
  check "a branch into an excluded range is found"
    (map (excluded unit . naming 0xaf0000) [0xea00003e, 0xea00007e, 0xea00003d, 0xe35200c8] == [[(0xaf0000, "stops")], [], [], []])
  let namesOf aUnit = map snd . stateNames [((), aUnit)] []
      pair at low high = applyChanges wide [Change at 0 low, Change (at + 4) 0 0xe1a00000, Change (at + 8) 0 high]
  check "another unit's name for the state is found by both addresses, in a word and in a pair"
    ( map (namesOf unit) [naming 0xaf0000 0x90000c, naming 0xaf0000 0x40900000, naming 0xaf0000 0x900010, pair 0xaf0000 0xe3003004 0xe3443090, pair 0xaf0000 0xe3002004 0xe3443090]
      == [[(0xaf0000, 0x90000c)], [(0xaf0000, 0x40900000)], [], [(0xaf0008, 0x40900004)], []]
      && null (namesOf unit {unitShares = [0x90000c]} (naming 0xaf0000 0x4090000c))
      && null (namesOf unit {unitPointers = [(0xaf0000, 0x4090000c)]} (naming 0xaf0000 0x4090000c)) )
  check "another unit's pair that names code past the entries is found"
    ( map (strayPointers unit []) [pair 0xaf0000 0xe30c240c 0xe3402061, pair 0xaf0000 0xe30c2408 0xe3402061, pair 0xaf0000 0xe30c340c 0xe3402061]
      == [[(0xaf0008, 0x61c40c)], [], []] )
  check "a guard over another stock word is refused" (isLeft (unitHeldStock unit {unitGuarded = [Change 0x61c40c 3 7]} image4 (bootWith 7)))
  check "a branch to itself behind the shared panic's svc is placed" (placeOver [Placed 8 stock (code [1, 2, panicSvc, self])] boot == Right [Change 16 3 panicSvc, Change 20 4 self])
  let over starts words' = E.Elf 0 [section 1 2 at offset size | (at, offset, size) <- starts] [] [] (code words')
      first = over [(0x100, 0, 4), (0x200, 4, 8)] [1, 2, 3]
      second = over [(0x100, 0, 4), (0x204, 4, 8)] [4, 5, 6]
      traps = applyChanges (B.replicate 0x300 0) [Change at 0 (if at == 0x100 then 9 else 0xe7f0def0) | at <- [0, 4 .. 0x2fc]]
      changed image before link = do
        (_, changesFrom) <- linkOverEntries [(0x100, 9)] before link
        applyChanges image <$> changesFrom image
      holdsFirst = changed traps Nothing first
  check "an exchanged link leaves the image as if it had been the first" ((holdsFirst >>= \image -> changed image (Just first) second) == changed traps Nothing second)
  check "an exchange refuses a parent that holds another link" (isLeft (holdsFirst >>= \image -> changed image (Just second) first))
  check "a link without the given entry is refused" (isLeft (linkOverEntries [(0x104, 9)] Nothing first))
  let startImage4 = B.replicate 0x109800 0
      clearEnd end = E.Elf 0 [section 1 2 0x69cf80 0 4] [] [] (code [end])
      held = startStock (clearEnd 0xaca400) startImage4
      wordOf at bytes = B.take 4 (B.drop (fromIntegral (at - 0x61c400 :: Word32)) bytes)
  check "a start link whose clear leaves the bank's base is refused" (isLeft (startStock (clearEnd 0xaca404) startImage4))
  check "parent and twin hold the bank's clear length" ([fmap (wordOf 0x69ce18 . side) held | side <- [parentStock, twinStock]] == replicate 2 (Right (code [0xe30b2800])))
  check "only the parent holds the wrappers' traps" ([fmap (wordOf 0x657380 . side) held | side <- [parentStock, twinStock]] == [Right (code [0xe7f0def0]), Right (code [0])])
  let task deepest = TaskStack
        { stackEntry = 0x100, stackCode = (0x100, 0x120), stackBytes = 0x400, stackServices = [(0x180, 40)], stackCompletions = [(0x1c0, deepest)], stackLimits = [(0x118, 8)]
        , stackHeld = [Held 0x120 7 "the priority is not 7"] }
      taskImage = applyChanges (B.replicate 0x200 0) (zipWith (`Change` 0) [0x100, 0x108 ..] [0xea000000] <> zipWith (`Change` 0) [0x108, 0x10c ..] [0xe92d4010, 0xeb00001b, 0xe12fff32, 0xeafffffc, 0xe92d4010, 0xe8bd8010, 7])
  check "a completion lies on the task's frame" (depth (task 672) taskImage == Right 680)
  check "the task keeps its room" (map (length . (`refusals` taskImage) . task) [672, 676] == [0, 1])
  check "a changed priority is refused" (refusals (task 672) (applyChanges taskImage [Change 0x120 7 5]) == ["the priority is not 7: 0x120 holds 0x5"])
  check "an entry that outgrows its completion's figure is refused" (isLeft (depth (task 672) {stackLimits = [(0x118, 4)]} taskImage))
  let holding at words' = applyChanges (B.replicate 0x701f00 0) (zipWith (`Change` 0) [at, at + 4 ..] words')
      -- Eight bytes and a conditional branch over a call of a function with 16, which calls the first again. Behind it a jump to a function with 40.
      paths = holding 0x40000 [0xe92d4010, 0x0a000000, 0xeb000002, 0xe8bd4010, 0xea000003, 0, 0xe24dd010, 0xebfffff7, 0xe12fff1e, 0xe92d4010, 0xe24dd020, 0xe8bd8010]
  check "the deepest path goes through the calls, and a jump gives the frame back" (CardWriter.deepest paths [0x40000, 0x40018, 0x40024] == [40, 16, 40])
  let erasing = CardWriter.refusals . holding 0x6ff84c
  check "an erase keeps its room" (map (length . erasing) [[0xe24dde8e, 0xe12fff1e], [0xe24dde8e, 0xe24dd004, 0xe12fff1e]] == [0, 1])
  let entered = [0x10289ec, 0x1028a80, 0x1028c4c, 0x1029584, 0x1029d00, 0x102a058, 0x102d1d8, 0x102d4e8, 0x1031928, 0x1031ad4, 0x1031b78, 0x1031c54, 0x1031ca8, 0x1031dc0, 0x103243c, 0x10324e8, 0x1033344, 0x103357c, 0x1033844, 0x1033b90, 0x1033e00, 0x1033e40, 0x1033ee8]
      gates = [0x1032a98]
      reach kind to at = kind .|. (((to - at - 8) `shiftR` 2) .&. 0xffffff)
      viewed words' = E.Elf 0 (section 1 6 0x13c2000 0 4 : [section 1 2 at offset 4 | ((at, _), offset) <- zip words' [4, 8 ..]]) [] [] (code (ret : map snd words'))
      inside' = [(at, reach 0xea000000 0x13c2000 at) | at <- entered] ++ [(at, reach 0xeb000000 0x13c2000 at) | at <- gates]
      views = liveViewPlaced (B.replicate 0x500000 0) . viewed
      without at = [word | word@(at', _) <- inside', at' /= at]
  check "the live view takes its range, its entries and its call" (fmap (map placedStart) (views inside') == Right (0x13c2000 : entered ++ gates))
  check "a live view without one of its entries or calls is refused" (all (isLeft . views . without) (entered ++ gates))
  check "a live view whose readout starts outside its range is refused"
    (all (\at -> isLeft (views ((at, reach 0xeb000000 0x102e2a4 at) : without at)) && isLeft (views ((at, reach 0xeb000000 0x13c8000 at) : without at))) gates)
  let receipts = [("c", "b", False), ("b", "a", True), ("x", "w", False)]
  check "a marked image is found through its descendants' receipts" (map (stagedFrom receipts) ["c", "b", "a", "x"] == [True, True, False, False])
  check "receipts in a ring end" (not (stagedFrom [("a", "b", False), ("b", "a", False)] "a"))

  getArgs >>= \units -> case units of
    [numbering, playback, property, record, card] -> do
      placed <- concat <$> mapM linkSpins [numbering, playback, card]
      check ("numbering, playback or the sector read spins: " ++ show placed) (null placed)
      read' <- B.readFile card >>= either fail pure . E.parseElf
      (spans, occupied) <- either fail pure (cardWithWritePlaced (B.replicate 0x100000 0) read')
      check "the sector read's code lies in its extents and traps fill the rest" (and
        [ B.take 4 (B.drop (fromIntegral (at - placedStart s)) (placedOwned s)) == code [0xe7f0def0]
        | s <- spans, at <- [placedStart s, placedStart s + 4 .. placedStart s + fromIntegral (B.length (placedOwned s)) - 4]
        , not (any (\(low, high) -> low < at + 4 && at < high) occupied) ])
      check "every extent of the sector read holds code" (and
        [any (\(low, _) -> placedStart s == low) occupied | s <- spans])
      mapM_ settingsLink [property, record]
      records <- parsed record
      check "the record store does not branch into itself at each stock entry" (and [maybe False inside (E.wordAt records at >>= E.directBranchTarget at) | at <- recordEntries])
    _ -> fail "usage: in-place-tests NUMBERING PLAYBACK PROPERTY RECORD_STORE CARD_READ"
