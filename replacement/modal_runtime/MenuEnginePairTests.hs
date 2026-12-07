{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}

module Main (main) where

import Control.Monad (unless)
import Data.Aeson (Value (..), object, (.=))
import Data.Aeson.Types (parseEither)
import qualified Data.ByteString as B
import Data.Bits (shiftR)
import Data.Either (isLeft, isRight)
import qualified Data.Map.Strict as M
import qualified Data.Text as T
import Data.Word (Word8, Word32)
import Replacement.ModalRuntime.MenuEngineClass
import Replacement.ModalRuntime.MenuEnginePair
import Replacement.ModalRuntime.TaskRecords (CapturedRead (..), taskDefinitionsBase, taskStackWindow)
import Replacement.ModalRuntime.MenuEngineTree
import System.Exit (exitFailure)

node :: Word32 -> Word32 -> Word32 -> Maybe Word32 -> Maybe [TableRow] -> TableNode
node at ident type_ parent rows = TableNode
  { nodeAddress = Address at, nodeId = ident, nodeType = type_, nodeClass = 0x10, nodeRowsPerPage = 9
  , nodeNoWrap = 0, nodeNoAvailability = 0, nodeRemember = 1, nodeParent = Address <$> parent
  , nodeWord10 = 0, nodeRows = rows, nodeLabels = Nothing }

-- A grandparent (id 5), the registered node at slot 3 (id 1) whose row 0 leads to a child with
-- its parent's id and whose row 1 leads to a type-5 node, a node that does not wrap, and a
-- package node registered at slot 0x61.
tree :: MenuTree
tree = menuTree (TablesDocument "image4" "strings"
  [ RegistryEntry 3 (Just (Address 0x1000)), RegistryEntry 4 Nothing, RegistryEntry 6 (Just (Address 0x4000))
  , RegistryEntry 8 (Just (Address 0x3000)), RegistryEntry 0x61 (Just (Address 0x00c4afd0)) ]
  [ node 0x500 5 0 Nothing (Just [TableRow 0 (NodeChild (Address 0x1000))])
  , node 0x1000 1 0 (Just 0x500) (Just [TableRow 0 (NodeChild (Address 0x2000)), TableRow 1 (NodeChild (Address 0x3000))])
  , node 0x2000 1 0 (Just 0x1000) (Just [TableRow 0 LeafChild])
  , node 0x3000 7 5 (Just 0x1000) (Just [TableRow 0 LeafChild])
  , (node 0x4000 8 0 (Just 0x500) (Just [TableRow 0 LeafChild])) {nodeNoWrap = 1}
  , node 0x00c4afd0 0x61 0 (Just 0x500) (Just [TableRow 0x70 LeafChild]) ])

-- | The rows of each test node, the block total stock keeps for it.
rowsIn :: Word32 -> Word32
rowsIn record = case record of
  0x1000 -> 2
  0x8000 -> 2
  0 -> 0
  _ -> 1

-- | A block with the open record, cursor and total at their offsets and the stack depth at
-- `0x424`; every stack frame is zero.
blockBytesAt :: Word32 -> Word32 -> Word32 -> Word32 -> B.ByteString
blockBytesAt depth record cursor total =
  word record <> B.replicate 4 0 <> word cursor <> B.replicate 12 0 <> word total <> B.replicate (0x424 - 0x1c) 0 <> word depth <> B.replicate 8 0
 where word value = B.pack [fromIntegral (value `shiftR` shift) | shift <- [0, 8, 16, 24]]

blockBytesFor :: Word32 -> Word32 -> Word32 -> B.ByteString
blockBytesFor = blockBytesAt 1

classOfAt :: Word32 -> Word32 -> Word32 -> StageEvent -> Either String EventClass
classOfAt depth record cursor event = (\block -> deriveClass tree block event) <$> menuBlock (blockBytesAt depth record cursor (rowsIn record))

classOf :: Word32 -> Word32 -> StageEvent -> Either String EventClass
classOf = classOfAt 1

stage :: Word32 -> Word32 -> Word32 -> StageEvent
stage kind slot ident = StageEvent kind slot ident 0

entry :: Int -> Word32 -> Word32 -> StageEvent -> Hit
entry core record cursor (StageEvent kind slot ident extra) =
  Hit StageEntry core (kind, slot, ident, extra) (Just 0xca4680) Nothing [blockBytesFor record cursor (rowsIn record), B.replicate 8 0] Nothing Nothing

fallback :: Int -> Hit
fallback core = Hit KindSwitch core (0, 0, 0, 0) (Just fallbackReturn) Nothing [] Nothing Nothing

-- | An entry to `0xbfa234` from inside `0xbfa800`.
serviceSwitch :: Int -> Hit
serviceSwitch core = Hit KindSwitch core (0xf, 3, 0x15, 0) (Just 0x00bfa8f0) Nothing [] Nothing Nothing

seek :: Int -> Hit
seek core = Hit Seek core (0xe, 3, 5, 0x1d) (Just 0x00c40100) Nothing [] Nothing Nothing

post :: Word32 -> Hit
post token = Hit EventPost 0 (0x1d, 0xf6, token, 0xf000) (Just 0xca47f0) Nothing [] Nothing Nothing

arm, apply :: Hit
arm = Hit (ValueSite StockValueArm) 0 (0, 0, 0, 0) Nothing Nothing [] Nothing Nothing
apply = Hit (ValueSite ValueApply) 0 (0xf6, 1, 0, 0) Nothing Nothing [] Nothing Nothing

notify :: Word32 -> Word32 -> Word32 -> Word32 -> Hit
notify kind landed ident class_ = Hit (ValueSite ValueNotify) 0 (kind, landed, ident, class_) (Just 0x00bface4) Nothing [] Nothing Nothing

withLive :: Word8 -> Observation -> Observation
withLive byte observation = observation {observationReads = observationReads observation ++ [("live-settings", B.replicate 450 byte)]}

valueCheck, requiredCheck :: [Observation] -> [Observation] -> Either String ValueReport
valueCheck = checkValueSeamObservations ArmOptional
requiredCheck = checkValueSeamObservations ArmRequired

segment :: [(B.ByteString)] -> [Hit] -> Observation
segment blocks hits = Observation "picker-keys" EngineResident
  ([(label, B.replicate 8 1) | label <- drop 1 engineReads] ++ [("menu-block", block) | block <- blocks]) hits Nothing

unloaded :: Observation -> Observation
unloaded observation = observation {observationResidency = EngineUnloaded}

entryAt :: Word32 -> Hit
entryAt sp = (entry 0 0x1000 0 (stage 4 3 1)) {hitSp = Just sp}

presenterAt :: Word32 -> Hit
presenterAt sp = Hit (parseSite "render-presenter-d40094-call-00c2eb6c") 0 (0x816, 0, 0, 0) Nothing (Just sp) [] Nothing Nothing

-- | A segment whose captured task records give task 1 the 0xc00-byte stack at `base`, through creation record 5,
-- with one stack word changed at `offset` (none for 0).
stackedAt :: Word32 -> Int -> [Hit] -> Observation
stackedAt base offset hits = Observation "picker-keys" EngineResident
  [ ("task-records", word 0 <> word 0 <> word (taskDefinitionsBase + 5 * 40) <> B.replicate (6720 - 12) 0)
  , ("task-definitions", B.replicate (5 * 40 + 16) 0 <> word 0xc00 <> word base <> B.replicate (4800 - 5 * 40 - 24) 0)
  , ("task-stacks", window) ] hits Nothing
 where
  CapturedRead _ low count = taskStackWindow
  changed = fromIntegral (base - low) + offset
  window = if offset == 0 then B.replicate count 0 else B.replicate changed 0 <> B.pack [1, 0, 0, 0] <> B.replicate (count - changed - 4) 0
  word :: Word32 -> B.ByteString
  word value = B.pack [fromIntegral (value `shiftR` shift) | shift <- [0, 8, 16, 24 :: Int]]

-- | The stock image's task 1 stack `[0x00a4c200, 0x00a4ce00)`.
stacked :: Int -> [Hit] -> Observation
stacked = stackedAt 0x00a4c200

main :: IO ()
main = do
  let fixture extra = object
        ["phase" .= String "picker-keys", "reads" .= ([] :: [Value]),
         "trace_hits" .= [object (["site" .= String "menu-stage-entry", "core" .= (0 :: Int),
           "r0" .= String "0x4", "r1" .= String "0x3", "r2" .= String "0x1", "r3" .= String "0x0",
           "memory" .= [String "01020304"]] ++ extra)]]
      legacy = parseEither (parseObservation EngineResident) (fixture [])
      withStack = parseEither (parseObservation EngineResident) (fixture
        ["stack_memory" .= [object ["kind" .= String "sp", "sp" .= (-4 :: Int),
          "address" .= String "0x1000", "bytes" .= String "05060708"]]])
  unless (fmap observationHits legacy == Right [Hit StageEntry 0 (4, 3, 1, 0) Nothing Nothing [B.pack [1, 2, 3, 4]] Nothing Nothing]
      && withStack == legacy) $ do
    putStrLn "FAIL: existing receipt reads survive optional stack-relative records"
    exitFailure
  let memoryFixture :: T.Text -> Value
      memoryFixture bytes = object
        ["phase" .= String "bytes","reads" .= [object ["label" .= String "payload","bytes" .= bytes]]
        ,"trace_hits" .= ([] :: [Value])]
      decodeBytes bytes = fmap observationReads (parseEither (parseObservation EngineResident) (memoryFixture bytes))
      largeHex = T.replicate 262144 "00ffA57c"
      expectedBytes = B.concat (replicate 262144 (B.pack [0,255,165,124]))
  unless (decodeBytes largeHex == Right [("payload",expectedBytes)]
    && decodeBytes "" == Right [("payload",B.empty)]
    && all (isLeft . decodeBytes) ["0","gg","é0","00ffA57cx"]) $ do
      putStrLn "FAIL: large mixed-case byte fields or malformed hex decoding"
      exitFailure
  let cases =
        [ ("a row step is owned", classOf 0x1000 0 (stage 4 3 1) == Right (OwnedEvent (RowMove Down)))
        , ("a step of the node's rows per page is a page move", classOf 0x1000 0 (stage 5 3 9) == Right (OwnedEvent (PageMove Up)))
        , ("a step of the rows per page with node word 0 is a row move", classOf 0x1000 0 (stage 5 0 9) == Right (OwnedEvent (RowMove Up)))
        , ("a step of zero rows is owned", classOf 0x1000 0 (stage 4 3 0) == Right (OwnedEvent ZeroStep))
        , ("a move with no open node is owned", classOf 0 0 (stage 4 3 1) == Right (OwnedEvent (RowMove Down)))
        , ("a block naming a record outside the tables is owned", classOf 0x6000 0 (stage 4 3 9) == Right (OwnedEvent (RowMove Down)))
        , ("a push is owned for every id", all (\ident -> classOf 0x1000 0 (stage 0xe 3 ident) == Right (OwnedEvent Push)) [0x17, 0x18, 0x1d])
        , ("a pop at stack depth 0 is owned", classOfAt 0 0x2000 0 (stage 0xf 3 0x1d) == Right (OwnedEvent Pop))
        , ("an open of a registered node is owned for every seek id",
            all (\ident -> classOf 0 0 (stage 1 3 ident) == Right (OwnedEvent Open)) [0, 0xe, 0x10, 0x11, 0x12, 0x17, 0x18, 0x1d])
        , ("an open of a package node is owned", classOf 0 0 (stage 1 0x61 0) == Right (OwnedEvent Open))
        , ("an open of an empty or out-of-range registry slot is owned", all (\slot -> classOf 0 0 (stage 1 slot 0x1d) == Right (OwnedEvent Open)) [4, 0x86])
        , ("a close is owned", classOf 0x1000 0 (stage 2 3 0x1d) == Right (OwnedEvent Close))
        , ("a group move is owned", classOf 0x1000 3 (stage 0x45 3 1) == Right (OwnedEvent (GroupMove GroupBack)))
        , ("a re-open is owned", classOf 0x1000 0 (stage 0x13 3 1) == Right (OwnedEvent Reopen))
        , ("kinds 6..0xb are owned on any node", classOf 0x3000 0 (StageEvent 0xa 3 1 0) == Right (OwnedEvent (FrameMove SeekPushMoveDownPop)))
        , ("kinds 0x10..0x12 are owned", all (\kind -> classOf 0x1000 0 (stage kind 3 0x1d) == Right (OwnedEvent (MultiLevel kind))) [0x10, 0x11, 0x12])
        , ("other kinds take the default arm", classOf 0x1000 0 (stage 3 3 1) == Right (OwnedEvent (DefaultArm 3)))
        , ("a block total other than the open node's rows is owned",
            fmap (\block -> deriveClass tree block (stage 4 3 1)) (menuBlock (blockBytesFor 0x1000 0 3)) == Right (OwnedEvent (RowMove Down)))
        , ("coverage counts each class by residency and ownership",
            fmap (M.toList . summaryClasses)
              (checkRole tree StockRole [segment [] [entry 0 0x1000 0 (stage 2 3 0x1d), entry 0 0x1000 0 (stage 3 3 1)], unloaded (segment [] [entry 0 0x1000 0 (stage 2 3 0x1d)])])
              == Right
                [ (Coverage EngineResident True "OwnedEvent (DefaultArm 3)", 1)
                , (Coverage EngineResident True "OwnedEvent Close", 1)
                , (Coverage EngineUnloaded True "OwnedEvent Close", 1) ])
        , ("a short block refuses", isLeft (menuBlock (B.replicate 0x42f 0)))
        , ("an entry to stock 0xbfa234 from the wrapper fails the owned role",
            isLeft (checkRole tree OwnedRole [segment [] [entry 0 0x1000 0 (stage 0xe 3 0x1d), fallback 0]]))
        , ("an entry to stock 0xbfa234 from anywhere fails the owned role",
            isLeft (checkRole tree OwnedRole [segment [] [entry 0 0x1000 0 (stage 0xe 3 0x1d), serviceSwitch 0]]))
        , ("the stock role reaches 0xbfa234 for every class and counts the wrapper's entries",
            fmap summaryFallbackEntries (checkRole tree StockRole [segment [] [entry 0 0x1000 0 (stage 0xe 3 0x1d), fallback 0, serviceSwitch 0]]) == Right 1)
        , ("an entry to stock 0xbfad04 fails the owned role",
            isLeft (checkRole tree OwnedRole [segment [] [entry 0 0x1000 0 (stage 0xe 3 0x1d), seek 0]]))
        , ("the stock role reaches 0xbfad04 for every class",
            fmap summaryEvents (checkRole tree StockRole [segment [] [entry 0 0x1000 0 (stage 0xe 3 0x1d), seek 0]]) == Right 1)
        , ("after unload the owned role reaches stock like stock",
            fmap summaryFallbackEntries (checkRole tree OwnedRole
              [unloaded (segment [] [entry 0 0x1000 0 (stage 0xe 3 0x1d), fallback 0, seek 0, entry 0 0x2000 0 (stage 0xf 3 0x1d), fallback 0])]) == Right 2)
        , ("a unit-halt entry fails the owned role after unload too",
            isLeft (checkRole tree OwnedRole [unloaded (segment [] [Hit UnitHalt 0 (0, 0, 0, 0) (Just 0) Nothing [] Nothing Nothing])]))
        , ("a segment's residency is that of its position, so a phase repeated after ram-unload is unloaded there",
            let segments = segmentResidencies ["ram-push", "segment keys", "segment check", "ram-unload", "segment keys"]
             in map (\(index, phase) -> residencyAt segments index phase) [(0, "keys"), (1, "check"), (2, "keys")]
                  == [Right EngineResident, Right EngineResident, Right EngineUnloaded])
        , ("an observation whose phase is not the run's segment at its position refuses",
            isLeft (residencyAt (segmentResidencies ["segment keys", "ram-unload", "segment check"]) 1 "keys"))
        , ("an observation past the run's segments refuses",
            isLeft (residencyAt (segmentResidencies ["segment keys"]) 1 "keys"))
        , ("a unit-halt entry fails the role",
            isLeft (checkRole tree OwnedRole [segment [] [Hit UnitHalt 0 (0, 0, 0, 0) (Just 0) Nothing [] Nothing Nothing]]))
        , ("a stage entry without its block read refuses",
            isLeft (checkRole tree OwnedRole [segment [] [Hit StageEntry 0 (4, 3, 1, 0) Nothing Nothing [] Nothing Nothing]]))
        , ("entries within the bound and an unchanged stack pass the stack check",
            fmap taskOneStackReport (checkStack 2000 [stacked 0 [entryAt 0x00a4cc78], stacked 0 []]) == Right (StackReport (Just (0x00a4cc78 - 2000)) Nothing))
        , ("an entry whose sp less the bound falls below task 1's stack fails",
            isLeft (checkStack 2000 [stacked 0 [entryAt 0x00a4c900]]))
        , ("the lowest changed stack word is the high-water mark",
            fmap (stackHighWater . taskOneStackReport) (checkStack 2000 [stacked 0 [entryAt 0x00a4cc78], stacked 0x800 []]) == Right (Just (0x00a4c200 + 0x800)))
        , ("task records that move task 1's stack 0x1000 lower move the check with it",
            fmap taskOneStackReport (checkStack 2000 [stackedAt 0x00a4b200 0 [entryAt 0x00a4bc78], stackedAt 0x00a4b200 0x800 []])
              == Right (StackReport (Just (0x00a4bc78 - 2000)) (Just (0x00a4b200 + 0x800))))
        , ("presenter calls inside task 1's stack pass and are counted",
            fmap taskOnePresenterCalls (checkStack 2000 [stacked 0 [entryAt 0x00a4cc78, presenterAt 0x00a4cc00], stacked 0 [presenterAt 0x00a4c300]]) == Right 2)
        , ("a presenter call whose sp lies below task 1's stack fails",
            isLeft (checkStack 2000 [stacked 0 [entryAt 0x00a4cc78, presenterAt 0x00a4b100]]))
        , ("a presenter call whose sp lies above task 1's stack fails",
            isLeft (checkStack 2000 [stacked 0 [presenterAt 0x00a4d000]]))
        , ("a presenter call without sp refuses the stack check",
            isLeft (checkStack 2000 [stacked 0 [(presenterAt 0x00a4cc00) {hitSp = Nothing}]]))
        , ("an entry sp above the captured stack's top fails though it lies in the stock extent",
            isLeft (checkStack 2000 [stackedAt 0x00a4b200 0 [entryAt 0x00a4cc78]]))
        , ("an entry sp below the captured stack's base fails",
            isLeft (checkStack 0 [stacked 0 [entryAt 0x00a4c100]]))
        , ("segments whose task records disagree on task 1's stack fail",
            isLeft (checkStack 2000 [stacked 0 [entryAt 0x00a4cc78], stackedAt 0x00a4b200 0 []]))
        , ("a stack outside the captured window fails",
            isLeft (checkStack 0 [stackedAt 0x00a49000 0 []]))
        , ("a task record that points outside the creation records fails",
            isLeft (checkStack 0 [(stacked 0 []) {observationReads = [(name, if name == "task-records" then B.replicate 6720 0xff else bytes) | (name, bytes) <- observationReads (stacked 0 [])]}]))
        , ("a task table read away from its declared address refuses",
            let read_ address = object ["phase" .= String "p", "trace_hits" .= ([] :: [Value]),
                  "reads" .= [object ["label" .= String "task-records", "address" .= String address, "bytes" .= String "00"]]]
             in isLeft (parseEither (parseObservation EngineResident) (read_ "0x4005ff10"))
                  && isRight (parseEither (parseObservation EngineResident) (read_ "0x4005ff0c")))
        , ("a high-water mark below the bound's floor fails",
            isLeft (checkStack 2000 [stacked 0 [entryAt 0x00a4cc78], stacked 0x100 []]))
        , ("a stage entry without sp refuses the stack check",
            isLeft (checkStack 2000 [stacked 0 [entry 0 0x1000 0 (stage 4 3 1)]]))
        , ("equal reads and posts pair", comparePair [segment [B.replicate 0x430 2] [post 1]] [segment [B.replicate 0x430 2] [post 1]] == Right ())
        , ("a differing block read fails the pair", isLeft (comparePair [segment [B.replicate 0x430 2] []] [segment [B.replicate 0x430 3] []]))
        , ("a differing 0x1d post fails the pair", isLeft (comparePair [segment [B.replicate 0x430 2] [post 1]] [segment [B.replicate 0x430 2] [post 2]]))
        , ("a missing engine read fails the pair", isLeft (comparePair [segment [] []] [segment [] []]))
        , ("an owned apply for each stock arm entry passes",
            fmap residentArmEntries (valueCheck [segment [] [arm, arm]] [segment [] [apply, apply]]) == Right 2)
        , ("a segment where neither role reaches IMAGE SIZE passes",
            fmap residentArmEntries (valueCheck [segment [] []] [segment [] []]) == Right 0)
        , ("an owned role that never applies where stock entered the arm refuses",
            isLeft (valueCheck [segment [] [arm]] [segment [] []]))
        , ("an owned apply where stock never entered the arm refuses",
            isLeft (valueCheck [segment [] []] [segment [] [apply]]))
        , ("the counts compare segment by segment",
            isLeft (valueCheck [segment [] [arm], segment [] []] [segment [] [], segment [] [apply]]))
        , ("the stock arm while resident refuses even after an owned apply",
            isLeft (valueCheck [segment [] [arm]] [segment [] [apply, arm]]))
        , ("stock value code after unload does not violate resident ownership",
            fmap residentArmEntries (valueCheck [segment [] [arm], segment [] [arm]] [segment [] [apply], unloaded (segment [] [arm])]) == Right 1)
        , ("roles with different segments refuse",
            isLeft (valueCheck [segment [] []] [segment [] [], segment [] []]))
        , ("a route that requires the arm passes with a resident arm entry matched by an apply",
            fmap residentArmEntries (requiredCheck [segment [] [], segment [] [arm]] [segment [] [], segment [] [apply]]) == Right 1)
        , ("a route that requires the arm refuses when neither role reaches IMAGE SIZE",
            isLeft (requiredCheck [segment [] []] [segment [] []]))
        , ("a route that requires the arm refuses when stock enters it only after unload",
            isLeft (requiredCheck [segment [] [], segment [] [arm]] [segment [] [], unloaded (segment [] [arm])]))
        , ("equal notifications in call order pass and are counted",
            fmap notificationCalls (valueCheck [segment [] [notify 2 1 0x1d 0xf6, notify 0xf 1 0x1a 0x104]]
              [segment [] [notify 2 1 0x1d 0xf6, notify 0xf 1 0x1a 0x104]]) == Right 2)
        , ("an owned role that leaves out a notification refuses",
            isLeft (valueCheck [segment [] [notify 2 1 0x1d 0xf6, notify 0xf 1 0x1a 0x104]] [segment [] [notify 2 1 0x1d 0xf6]]))
        , ("notifications in another order refuse",
            isLeft (valueCheck [segment [] [notify 2 1 0x1d 0xf6, notify 0xf 1 0x1a 0x104]]
              [segment [] [notify 0xf 1 0x1a 0x104, notify 2 1 0x1d 0xf6]]))
        , ("a notification with another class refuses",
            isLeft (valueCheck [segment [] [notify 0xf 1 0x1a 0x104]] [segment [] [notify 0xf 1 0x1a 0xf6]]))
        , ("notifications compare segment by segment",
            isLeft (valueCheck [segment [] [notify 0xf 1 0x1a 0x104], segment [] []] [segment [] [], segment [] [notify 0xf 1 0x1a 0x104]]))
        , ("notifications compare after unload too",
            isLeft (valueCheck [unloaded (segment [] [notify 0xf 1 0x1a 0x104])] [unloaded (segment [] [])]))
        , ("equal live settings pass and are counted",
            fmap liveSettingsSegments (valueCheck [withLive 1 (segment [] []), segment [] []] [withLive 1 (segment [] []), segment [] []]) == Right 1)
        , ("live settings that differ at a segment's end refuse",
            isLeft (valueCheck [withLive 1 (segment [] [])] [withLive 2 (segment [] [])]))
        , ("live settings read by one role only refuse",
            isLeft (valueCheck [withLive 1 (segment [] [])] [segment [] []]) && isLeft (valueCheck [segment [] []] [withLive 1 (segment [] [])]))
        , ("a repeated live-settings read refuses",
            isLeft (valueCheck [withLive 1 (withLive 1 (segment [] []))] [withLive 1 (withLive 1 (segment [] []))]))
        , ("a failure names every failing rule",
            case valueCheck [withLive 1 (segment [] [notify 0xf 1 0x1a 0x104])] [withLive 2 (segment [] [])] of
              Left failure -> any ("0xd5b350 notifications:" `T.isPrefixOf`) (T.lines (T.pack failure))
                && any ("live settings:" `T.isPrefixOf`) (T.lines (T.pack failure))
              Right _ -> False)
        , ("a passing check is a report, not a refusal",
            isRight (valueCheck [withLive 1 (segment [] [arm, notify 4 1 0x1d 0xf6])] [withLive 1 (segment [] [apply, notify 4 1 0x1d 0xf6])]))
        , ("both roles must declare stock's IMAGE SIZE arm and notification and the owned role its apply seam",
            let declared :: [(T.Text, T.Text)] -> Value
                declared sites = object ["declared_trace_sites" .= [object ["label" .= label, "address" .= address] | (label, address) <- sites]]
                armSite = ("stock-value-size-arm", "00d51b58")
                notifySite = ("value-notify", "00d5b350")
                applySite = ("owned-value-apply", "00a90000")
             in requireValueDeclarations StockRole (declared [armSite, notifySite]) == Right ()
                  && requireValueDeclarations OwnedRole (declared [armSite, notifySite, applySite]) == Right ()
                  && isLeft (requireValueDeclarations OwnedRole (declared [armSite, notifySite]))
                  && isLeft (requireValueDeclarations StockRole (declared [armSite]))
                  && isLeft (requireValueDeclarations OwnedRole (declared [armSite, applySite]))
                  && isLeft (requireValueDeclarations StockRole (declared [armSite, ("value-notify", "00d5b354")]))
                  && isLeft (requireValueDeclarations StockRole (declared []))
                  && isLeft (requireValueDeclarations StockRole (declared [("stock-value-size-arm", "00d51b5c"), notifySite])))
        ]
      failures = [label | (label, passed) <- cases, not passed]
  mapM_ (putStrLn . ("FAIL: " ++)) failures
  unless (null failures) exitFailure
  putStrLn ("menu engine pair tests passed: " ++ show (length cases))
