-- | Stock's order of a picture's operations against ours. The model below states the rules; stock's own run has to meet it
-- before ours is compared.
module PictureOrderCases (code, scenarios, stockScenario, ownedScenario, failureScenarios, scratchName) where

import Data.Bits (clearBit, popCount, setBit, shiftR, testBit, xor, (.&.))
import qualified Data.ByteString as B
import Data.List (nub)
import Data.Word (Word32)
import Replacement.FileService.Native

imageBase, orderEntry, stateLookup, conditionSetter, startEvent, kinds, features, classes :: Word32
imageBase = 0x61c400
orderEntry = 0xe85378
stateLookup = 0xe87ad4
conditionSetter = 0xe804c0
startEvent = 0xe843d4
kinds = 0xe8a850
features = 0xe8a5bc
classes = 0xe8c918

code :: Code
code = Code
  { codeImageBase = imageBase
  , codeExtents = [("order", Extent orderEntry 0xe85a4c)]
  , codeStockFunctions = [(orderEntry, 0xe85a4c - orderEntry)]
  , codeRetained =
      [ ("code-fill", Extent 0x7221a0 0x7221c8), ("code-lists", Extent 0xe6dc5c 0xe6ddf4), ("code-record", Extent 0xe84058 0xe84164)
      , ("code-sets", Extent 0xeb0d1c 0xeb1014)
      ]
  , codeRetainedFunctions =
      [ (0x7221a0, 40), (0xe6dc5c, 56), (0xe6dc94, 92), (0xe6dcf0, 56), (0xe6dd28, 92), (0xe6dd84, 112), (0xe84058, 64)
      , (0xe84098, 116), (0xe8410c, 88), (0xeb0d1c, 68), (0xeb0d60, 64), (0xeb0ea0, 56), (0xeb0f38, 68), (0xeb0f7c, 152)
      ]
  }

-- Memory ------------------------------------------------------------------------------

stateBase, records, recordBytes, scratch :: Word32
stateBase = 0xa00000
records = 0x015965f0
recordBytes = 464
scratch = 0x015afee0

scratchName :: String
scratchName = "scratch"

tableLow, tableHigh :: Word32
tableLow = 0xe89170
tableHigh = 0xe8d1f0

newtype Members = Members Integer

members :: [Word32] -> Members
members = foldl' insert (Members 0)

insert, delete :: Members -> Word32 -> Members
insert (Members bits) item = Members (setBit bits (fromIntegral item))
delete (Members bits) item = Members (clearBit bits (fromIntegral item))

member :: Members -> Word32 -> Bool
member (Members bits) item = testBit bits (fromIntegral item)

setWords :: Int -> Members -> B.ByteString
setWords count (Members bits) = words32le [fromInteger ((bits `shiftR` (32 * index)) .&. 0xffffffff) | index <- [0 .. count - 1]]

-- Rules ---------------------------------------------------------------------------------

data Rule = Rule {ruleEvent :: Word32, ruleGuard :: Maybe [Word32], ruleNeeds :: [Word32]}

wordIn :: B.ByteString -> Word32 -> Word32
wordIn image address = foldr (\index value -> value * 256 + fromIntegral (B.index image (fromIntegral (address - imageBase) + index))) 0 [0 .. 3]

listAt :: B.ByteString -> Word32 -> [Word32]
listAt image address = takeWhile (/= maxBound) (map (wordIn image) [address, address + 4 ..])

rulesAt :: B.ByteString -> Word32 -> [Rule]
rulesAt image address = case wordIn image address of
  event | event == maxBound -> []
        | otherwise -> Rule event (case wordIn image (address + 4) of 0 -> Nothing; guard' -> Just (listAt image guard')) (listAt image (wordIn image (address + 8))) : rulesAt image (address + 12)

tableAt :: B.ByteString -> Word32 -> [(Word32, [Rule])]
tableAt image address = case wordIn image address of
  condition | condition == maxBound -> []
            | otherwise -> (condition, rulesAt image (wordIn image (address + 4))) : tableAt image (address + 8)

classesAt :: B.ByteString -> Word32 -> [(Word32, Word32)]
classesAt image address = case wordIn image address of
  event | event == maxBound -> []
        | otherwise -> (event, wordIn image (address + 4)) : classesAt image (address + 8)

-- Model ---------------------------------------------------------------------------------

data Input = Input {inputName :: String, inputIndex :: Word32, inputStep :: Word32, inputConditions :: Members, inputReached :: Members, inputStartsReach :: Bool, inputFailed :: [Word32]} -- failed operations, by the event of their start

data Run = Run
  { runExpected, runWaiting, runReached :: Members
  , runStarts :: [(Word32, Members)] -- with what is reached once the start has returned
  , runGuard, runNeeds :: Maybe [Word32] -- the lists stock's scratch holds
  , runLongest :: Int
  , runLocks :: [Int] -- how many starts had gone before each operation that was given up
  , runGivenUp :: [Word32]
  }

order :: B.ByteString -> Input -> Run
order image input = maybe id (flip (decide Nothing)) kind (foldl' (\run (index, rules) -> decide (Just index) run rules) begun active)
  where
    begun = Run (members []) (members []) (inputReached input) [] Nothing Nothing 0 [] []
    holds = member (inputConditions input)
    active = [(index, rules) | (index, (condition, rules)) <- zip [0 :: Int ..] (tableAt image features), holds condition]
    kindLists = [rules | (condition, rules) <- tableAt image kinds, holds condition]
    kind = case kindLists of [] -> Nothing; rules : _ -> Just rules
    byKind event = any (any ((== event) . ruleEvent)) kindLists
    passOver run event = run {runReached = insert (runReached run) event, runWaiting = delete (runWaiting run) event}
    operation event = lookup event [pair | pair@(_, value) <- classesAt image classes, value /= maxBound] == Just 0xf0000000
    applies = maybe True (\conditions -> not (null conditions) && all holds conditions) . ruleGuard
    -- The ends of failed operations whose start is reached, and whatever waits for them. A mark hands the loss on even when it is reached.
    lost = grow (concat [start + 1 : marksOf start | start <- inputFailed input, member (inputReached input) start])
    grow found = let more = [event | (event, needs) <- waits, event `notElem` found, any (`elem` found) needs, not (operation event && member (inputReached input) event)]
                  in if null more then found else grow (found ++ concat [event : concat [event + 1 : marksOf event | operation event] | event <- more])
    waits = [(ruleEvent rule, concat [ruleNeeds other | other <- every, ruleEvent other == ruleEvent rule, applies other]) | not (null (inputFailed input)), rule <- every]
    every = concatMap snd active ++ maybe [] id kind
    decide own run rules = case rules of
      [] -> run
      rule : _ ->
        let event = ruleEvent rule
            (group, rest) = span ((== event) . ruleEvent) rules
            marked = run {runExpected = insert (runExpected run) event}
         in decide own (settle own event group marked) rest
    settle own event group run
      | member (runReached run) event = run
      | inputStep input == 2 && event /= 210 = foldl' passOver run (event : [event + 1 | operation event])
      | Just _ <- own, byKind event = run
      | 215 `elem` needs = looked {runExpected = delete (runExpected run) event}
      | operation event, any (`elem` lost) needs = foldl' passOver looked {runGivenUp = runGivenUp run ++ [event], runLocks = runLocks run ++ [length (runStarts run)]} (event : event + 1 : marksOf event)
      | all (\need -> member (runReached run) need || need `elem` lost) needs =
          let reached = if inputStartsReach input then insert (runReached run) event else runReached run
           in looked {runReached = reached, runStarts = runStarts run ++ [(event, reached)]}
      | otherwise = looked {runWaiting = insert (runWaiting run) event}
      where
        others = [rule | (index, rules) <- active, Just index /= own, rule <- rules, ruleEvent rule == event]
        seen = group ++ others
        needs = concat [ruleNeeds rule | rule <- seen, applies rule]
        guards = [conditions | rule <- seen, Just conditions <- [ruleGuard rule]]
        looked = run {runNeeds = Just needs, runGuard = if null guards then runGuard run else Just (last guards), runLongest = maximum (runLongest run : length needs : map length guards)}

-- Scenarios -----------------------------------------------------------------------------

scenario :: B.ByteString -> Input -> Run -> Scenario
scenario image input run = Scenario
  { scenarioName = inputName input
  , scenarioEntry = orderEntry
  , scenarioData =
      [ constant "tables" tableLow (B.take (fromIntegral (tableHigh - tableLow)) (B.drop (fromIntegral (tableLow - imageBase)) image))
      , constant "state" (stateBase + 0x27c0) (words32le [0, 0, 0, inputStep input])
      , DataRegion "sets" (record + 0x300) (B.concat [word32le 0, B.replicate 8 0xff, setWords 7 (inputReached input) `after` B.replicate 28 0xff, B.replicate 28 0xff])
          (B.concat [word32le 0, setWords 2 (inputConditions input), setWords 7 (runReached run) `after` setWords 7 (runExpected run), setWords 7 (runWaiting run)])
      ]
  , scenarioCalls = [Call orderEntry [inputIndex input] [] False]
  , scenarioServices =
      Service stateLookup [("r0", inputIndex input)] [("r0", stateBase)] [] []
        : Service conditionSetter [("r0", inputIndex input)] [("r0", 0)] [] [AtAddress (record + 0x304) 0 (setWords 2 (inputConditions input))]
        : [ Service startEvent [("r0", inputIndex input), ("r1", event)] [("r0", 0)] [] [AtAddress (record + 0x328) 0 (setWords 7 reached)]
          | (event, reached) <- runStarts run
          ]
  , scenarioResults = []
  , scenarioStop = Nothing
  }
  where
    record = records + inputIndex input * recordBytes
    constant name address bytes = DataRegion name address bytes bytes
    after second first = first <> second

-- | Stock collects the conditions of a guard and the events of the rules in a scratch area.
stockScenario :: (Scenario, Run) -> Scenario
stockScenario (current, run) = current {scenarioData = scenarioData current ++ [DataRegion scratchName scratch (B.replicate 0x120 0) (B.concat [B.replicate 12 0, list (runGuard run), list (runNeeds run), B.replicate 12 0])]}
  where
    list = maybe (B.replicate 0x84 0) (\items -> words32le (fromIntegral (length items) : take 32 (items ++ repeat maxBound)))

-- | What the operations of a still report on their way, from two recorded pictures; 120 from the steps' table.
marksOf :: Word32 -> [Word32]
marksOf start = case start of 50 -> [120]; 56 -> [121]; 58 -> [122]; 60 -> [123]; 62 -> [124]; 66 -> [126]; _ -> []

failureBase, pictureCount :: Word32
failureBase = 0x139e000
pictureCount = 201

-- | Ours also keeps the failed operations of each picture. Those of an earlier picture go.
ownedScenario :: (Scenario, Run) -> Scenario
ownedScenario (current, _) = current {scenarioData = scenarioData current ++ [failedOperations [] []]}

-- | The steps of the operations and what each reports.
steps :: B.ByteString -> DataRegion
steps image = DataRegion "steps" low bytes bytes
  where
    (low, high) = (0xea2b00, 0xea8300)
    bytes = B.take (fromIntegral (high - low)) (B.drop (fromIntegral (low - imageBase)) image)

failedOperations :: [Word32] -> [Word32] -> DataRegion
failedOperations before kept = DataRegion "failures" failureBase (table before) (table kept)
  where table starts = setWords 4 (members (map (`div` 2) starts)) <> B.replicate (fromIntegral pictureCount * 16 - 16) 0

-- | Whole pictures in which one operation fails, for each that starts: the order when its end arrives, and each one after it.
-- 'Left' is a picture that would never end. The events that come from outside and the marks of each operation are those of two
-- recorded pictures.
failureScenarios :: B.ByteString -> [Either String Scenario]
failureScenarios image =
  [ result
  | (name, conditions) <- [("jpeg", [0, 7, 8, 12, 13, 16, 19, 21, 24, 27, 28, 31, 50]), ("raw-and-jpeg", [0, 7, 8, 12, 13, 15, 16, 19, 21, 24, 27, 28, 31, 50])]
  , victim <- starting (members conditions) (members outside) []
  , result <- run name (members conditions) victim (0 :: Int) (members outside) [] []
  ]
  where
    outside = [0, 1, 6, 7, 10, 12, 13, 14, 171, 181, 186, 190, 197, 212]
    operation event = lookup event [pair | pair@(_, value) <- classesAt image classes, value /= maxBound] == Just 0xf0000000
    startsOf conditions reached failed = nub (map fst (runStarts (order image (Input "" 0 0 conditions reached False failed))))
    ends starts = [start + 1 : marksOf start | start <- starts, operation start]
    starting conditions reached running
      | null starts && null running = []
      | otherwise = filter operation starts ++ starting conditions (foldl' insert reached (starts ++ concat (take 1 running))) (drop 1 running ++ ends starts)
      where starts = startsOf conditions reached []
    run name conditions victim turn reached running before
      | null starts && null running && null (runGivenUp decided) = [if all (member (runReached decided)) [event | event <- [0 .. 216], member (runExpected decided) event] then Right current else Left (label ++ " waits for an event that does not come")]
      | otherwise = [Right current | failed] ++ run name conditions victim (turn + 1) (foldl' insert (runReached decided) (starts ++ concat (take 1 running))) (drop 1 running ++ ends starts) after
      where
        label = "failure-" ++ name ++ "-" ++ show victim ++ "-" ++ show turn
        failed = not (null before) || member reached (victim + 1)
        known = if null before then [victim | failed] else before
        after = nub (known ++ runGivenUp decided)
        input = Input label 0 0 conditions reached False known
        decided = order image input
        starts = nub (map fst (runStarts decided))
        base = scenario image input decided
        stale = 100
        saves = fromIntegral (length (filter (`elem` [62, 64, 66]) (runGivenUp decided)))
        locked = [Service 0x7235d8 [] [("r0", 0x13)] [] [], Service 0x7236b0 [("r0", 0x13)] [("r0", 0)] [] []]
        (early, late) = splitAt 2 (scenarioServices base)
        between = concat [concat [locked | gone <- runLocks decided, gone == index] ++ [service | service <- take 1 (drop index late)] | index <- [0 .. length late]]
        current = base
          { scenarioServices = early ++ locked ++ between
          , scenarioData = scenarioData base ++ [steps image, failedOperations (stale : known) after, DataRegion "files" (records + 0x3a8) (B.pack [3, 5, 0xff, 0xff]) (B.pack [3 + saves, 5 + saves, 0xff, 0xff])]
          }

-- | The conditions a picture of each kind can hold together with one feature, everything by chance, and whole pictures.
scenarios :: B.ByteString -> [(Scenario, Run)]
scenarios image = [(scenario image input run, run) | input <- inputs, let run = order image input, runLongest run <= 32]
  where
    inputs = zipWith named [0 :: Int ..] (singles ++ chances ++ concatMap picture pictures)
    named index input = input {inputName = "order-" ++ show index ++ "-" ++ inputName input}
    events = [0 .. 216] :: [Word32]
    singles =
      [ Input ("feature-" ++ show feature ++ "-kind-" ++ show kind) 1 0 (members [kind, feature]) (members []) False []
      | (feature, _) <- tableAt image features, (kind, _) <- tableAt image kinds
      ]
    chances =
      [ Input ("chance-" ++ show seed) (seed `mod` 3) (seed `mod` 4 `mod` 3) (pick (seed * 7 + 1) 3 [0 .. 50]) (pick (seed * 11 + 5) 2 events) (odd seed) []
      | seed <- [1 .. 160]
      ]
    pick seed share items = members [item | item <- items, popCount (mix (seed * 0x9e3779b9 + item)) `mod` share == 0]
    mix value = let first = (value `xor` (value `shiftR` 15)) * 0x85ebca6b in first `xor` (first `shiftR` 13)
    pictures =
      [ ("jpeg", members [0, 7, 8, 19, 11, 16, 13, 15, 21, 24, 27, 29, 31, 34], False)
      , ("jpeg-other-end", members [0, 7, 8, 19, 11, 16, 13, 15, 21, 24, 27, 29, 31, 34], True)
      , ("record", members [1, 8, 19, 12, 16, 13, 14, 22, 25, 26, 28, 32, 33, 50], False)
      , ("record-other-end", members [1, 8, 19, 12, 16, 13, 14, 22, 25, 26, 28, 32, 33, 50], True)
      ]
    -- Every start is reached at once, and its end one round later, the lowest or the highest first.
    picture (name, conditions, highest) = go (0 :: Int) (members (filter (`notElem` [180, 190, 194]) [160 .. 214])) []
      where
        go turn reached running
          | turn > 60 = []
          | null starts && null running = [input]
          | otherwise = input : go (turn + 1) (foldl' insert (foldl' insert reached starts) ended) (filter (`notElem` ended) (running ++ map (+ 1) (filter even starts)))
          where
            input = Input (name ++ "-" ++ show turn) 0 0 conditions reached False []
            starts = map fst (runStarts (order image input))
            ended = case running of [] -> []; _ -> [if highest then maximum running else minimum running]
