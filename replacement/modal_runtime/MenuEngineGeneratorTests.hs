{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}
module Main where

import Control.Monad (unless)
import Data.Aeson ((.=))
import qualified Data.Aeson as J
import qualified Data.Aeson.Key as K
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.List (isInfixOf)
import Data.Word (Word32)
import Numeric (showHex)
import qualified Replacement.ModalRuntime.MenuEngineCases as C
import qualified Replacement.ModalRuntime.MenuEngineTree as T

main :: IO ()
main = treeGeneration >> caseExtraction

check :: String -> Bool -> IO ()
check label passed = unless passed (fail label)

decode :: J.FromJSON b => J.Value -> Either String b
decode value = case J.fromJSON value of
  J.Success parsed -> Right parsed
  J.Error reason -> Left reason

hexText :: Word32 -> String
hexText value = "0x" ++ showHex value ""

-- * Tree generator

stringRef :: Word32 -> J.Value
stringRef identity = J.object ["id" .= hexText identity, "text" .= J.Null]

data NodeSpec = NodeSpec {specAddress :: Word32, specWord4 :: Int, specRows :: Int, specChild :: Maybe Word32, specParent :: Maybe Word32}

nodeJson :: NodeSpec -> J.Value
nodeJson spec = J.object
  [ "address" .= hexText (specAddress spec), "id" .= (1 :: Int), "type" .= (0 :: Int), "property_or_class" .= (0x104 :: Int)
  , "kind" .= specRows spec, "word4" .= specWord4 spec, "word5" .= (0 :: Int), "flag" .= (1 :: Int)
  , "parent" .= fmap hexText (specParent spec), "word10" .= (42 :: Int)
  , "rows" .= [J.object ["row" .= (0 :: Int), "child" .= fmap hexText (specChild spec)], J.object ["row" .= (1 :: Int), "child" .= J.Null]]
  , "labels" .= [J.object ["preview_icon" .= stringRef 0, "list_icon" .= stringRef 0x780140, "help" .= stringRef 0x12, "name" .= stringRef 0x34]]
  , "registry_ids" .= ([] :: [Int]), "referenced_by" .= ([] :: [Int]), "raw_hex" .= ("" :: String) ]

tablesJson :: String -> [NodeSpec] -> [Maybe Word32] -> J.Value
tablesJson image nodes registry = J.object
  [ "schema" .= (1 :: Int)
  , "inputs" .= J.object ["image4_sha256" .= image, "strings_sha256" .= T.stringsPin]
  , "registry" .= [J.object ["id" .= slot, "address" .= fmap hexText entry] | (slot, entry) <- zip [0 :: Int ..] registry]
  , "nodes" .= map nodeJson nodes ]

page, picker :: NodeSpec
page = NodeSpec 0x78ea98 0 7 (Just 0x789ea4) Nothing
picker = NodeSpec 0x789ea4 0 7 Nothing (Just 0x78ea98)

registryOf :: [Maybe Word32]
registryOf = Nothing : Just 0x78ea98 : replicate (0x86 - 2) Nothing

generateFrom :: J.Value -> Either String T.Generated
generateFrom value = decode value >>= T.generate (const (replicate 64 'a')) "tables-sha"

treeGeneration :: IO ()
treeGeneration = do
  generated <- either fail pure (generateFrom (tablesJson T.image4Pin [page, picker] registryOf))
  let tree = T.generatedTree generated
      records = T.generatedRecords generated
  check "page node refers to the picker by position"
    ("Row { token: RowToken::new(0x0), child: RowChild::Node(NodeRef::new(1)) }" `isInfixOf` tree)
  check "picker node names its parent and flags"
    ("wrap: Wrap::Wraps, availability: Availability::Queried, remember: Remember::On, parent: Some(NodeRef::new(0))" `isInfixOf` tree)
  check "labels move to their own output" ("list_icon: StringId::new(0x780140)" `isInfixOf` T.generatedLabels generated && not ("StringId" `isInfixOf` tree))
  check "labels are bound to the same tree identity and node order"
    (("static LABELS: LabelTable<'static> = LabelTable { tree: TreeIdentity([" ++ concat (replicate 31 "0xaa, ") ++ "0xaa]), by_node: &[")
      `isInfixOf` T.generatedLabels generated
       && all (`isInfixOf` T.generatedLabels generated) ["// 0x78ea98", "// 0x789ea4"])
  check "tree data sits in the engine section" ("#[link_section = \".menu_engine.rodata\"]\nstatic TREE: Tree" `isInfixOf` tree)
  check "registry slot 1 is the page" ("        Some(NodeRef::new(0)), // 0x1" `isInfixOf` tree)
  check "tree carries the identity" (("identity: TreeIdentity([" ++ concat (replicate 31 "0xaa, ") ++ "0xaa])") `isInfixOf` tree)
  check "records carry the same identity and addresses in node order"
    ("tree: TreeIdentity([0xaa" `isInfixOf` records && "RecordAddress::new(0x78ea98), // 0" `isInfixOf` records && "RecordAddress::new(0x789ea4), // 1" `isInfixOf` records)
  check "another image refuses" (isLeft (generateFrom (tablesJson "00" [page, picker] registryOf)))
  check "a flag outside 0 and 1 refuses" (isLeft (generateFrom (tablesJson T.image4Pin [page {specWord4 = 2}, picker] registryOf)))
  check "zero rows per page refuses" (isLeft (generateFrom (tablesJson T.image4Pin [page, picker {specRows = 0}] registryOf)))
  check "a child outside the nodes refuses" (isLeft (generateFrom (tablesJson T.image4Pin [page {specChild = Just 0x700000}, picker] registryOf)))
  check "a short registry refuses" (isLeft (generateFrom (tablesJson T.image4Pin [page, picker] (take 4 registryOf))))
  check "an unresolved node refuses"
    (isLeft (generateFrom (J.object ["schema" .= (1 :: Int), "inputs" .= J.object ["image4_sha256" .= T.image4Pin, "strings_sha256" .= T.stringsPin], "registry" .= ([] :: [Int]), "nodes" .= [J.object ["address" .= ("0x1" :: String), "unresolved" .= ("pointer outside image" :: String)]]])))
  let wordsHex = concatMap (\value -> concat [pad (showHex ((value `div` (256 ^ i)) `mod` 256) "") | i <- [0 :: Int .. 3]])
      pad digits = replicate (2 - length digits) '0' ++ digits
      planWrite role at values = J.object ["address" .= show at, "new" .= wordsHex values, "role" .= (role :: String), "region" .= ("menu_parent" :: String)]
      planJson values labels extra = J.object ["writes" .=
        ([ planWrite "parent node +0x20 values pointer" (0x78ea98 + 0x20 :: Word32) [0x00c4a800]
         , planWrite "parent values array with the two items" (0x00c4a800 :: Word32) values
         , planWrite "parent labels array with the two items" (0x00c4a920 :: Word32) labels ] ++ extra)]
      header values = [0x61, 0, 0x281, 7, 0, 0, 1, 0x78ea98, values, 0, 1] :: [Word32]
      slotHeader = planWrite "slot list node header" (0x00c4b000 :: Word32) (header 0x00c4b100)
      slotValues = planWrite "slot list values" (0x00c4b100 :: Word32) [0x70, 0x789ea4, 0x7ffffffe, 0]
      slotRegistry = planWrite "registry entry for the slot page" (0x0081babc + 4 * 0x61 :: Word32) [0x00c4b000]
      stockValues = [0, 0x789ea4, 1, 0] :: [Word32]
      stockLabels = [0, 0x780140, 0x12, 0x34] :: [Word32]
      overlaid :: [Word32] -> [Word32] -> [J.Value] -> Either String T.Generated
      overlaid values labels extra = do
        let tables = tablesJson T.image4Pin [page, picker] registryOf
        document <- decode tables
        arrays <- T.parseStockArrays tables
        overlay <- T.parsePackagePlan (planJson values labels extra)
        composed <- T.composePackage overlay arrays document
        T.generateComposed (const (replicate 64 'a')) "tables-sha" composed
      ends = [0x7ffffffe, 0] :: [Word32]
      labelEnd = replicate 4 0xffffffff :: [Word32]
      packageRow = stockValues ++ [0x7d, 0x00c4b000] ++ ends
      packageLabels = stockLabels ++ [0x846, 0, 0, 0] ++ labelEnd
  composed <- either fail pure (overlaid packageRow packageLabels [slotHeader, slotValues, slotRegistry])
  let composedTree = T.generatedTree composed
  check "an appended row whose child is a package header names the package node"
    ("Row { token: RowToken::new(0x7d), child: RowChild::Node(NodeRef::new(2)) }" `isInfixOf` composedTree)
  check "the package node takes its rows from the plan, its children resolved"
    ("[Row { token: RowToken::new(0x70), child: RowChild::Node(NodeRef::new(1)) }]" `isInfixOf` composedTree)
  check "the package node's record follows the decoded ones" ("RecordAddress::new(0xc4b000), // 2" `isInfixOf` T.generatedRecords composed)
  check "a registry write names the package node" ("        Some(NodeRef::new(2)), // 0x61" `isInfixOf` composedTree)
  check "the composed node keeps its decoded rows first"
    ("[Row; 3] = [Row { token: RowToken::new(0x0), child: RowChild::Node(NodeRef::new(1)) }" `isInfixOf` composedTree)
  check "the composed tree has another identity" (T.generatedIdentity composed == replicate 64 'a')
  check "an appended row whose child is a decoded node keeps it"
    (either (const False) (("Row { token: RowToken::new(0x7e), child: RowChild::Node(NodeRef::new(1)) }" `isInfixOf`) . T.generatedTree)
      (overlaid (stockValues ++ [0x7e, 0x789ea4] ++ ends) (stockLabels ++ [0x847, 0, 0, 0] ++ labelEnd) []))
  check "a package row child that names no node refuses" (isLeft (overlaid packageRow packageLabels []))
  check "a package header whose values neither the plan nor the stock tables hold refuses"
    (isLeft (overlaid packageRow packageLabels [slotHeader]))
  selectTree <- either fail (pure . T.generatedTree)
    (overlaid (stockValues ++ [0x7e, 0x00c4b140] ++ ends) (stockLabels ++ [0x847, 0, 0, 0] ++ labelEnd)
      [planWrite "select list node header" (0x00c4b140 :: Word32) (header 0x00c489b4)])
  check "the select list's values are the linked rb_select_values"
    ("Values::Linked(unsafe { &rb_select_values })" `isInfixOf` selectTree && "static rb_select_values: [u32; 18];" `isInfixOf` selectTree)
  check "a package whose rows do not begin with the decoded rows refuses"
    (isLeft (overlaid ([5, 0x789ea4, 1, 0, 0x7d, 0x00c4b000] ++ ends) packageLabels [slotHeader, slotValues]))
  check "a package values array without its terminator refuses"
    (isLeft (overlaid (stockValues ++ [0x7d, 0x00c4b000]) (stockLabels ++ labelEnd) [slotHeader, slotValues]))

-- * Case extractor

hit :: String -> Integer -> Word32 -> [Word32] -> J.Value
hit site instructions lr registers = J.object
  [ "site" .= site, "core" .= (0 :: Int), "instructions" .= instructions, "lr" .= hexText lr
  , "registers" .= J.object [K.fromString ("r" ++ show index) .= hexText value | (index, value) <- zip [0 :: Int ..] registers] ]

write :: Integer -> Word32 -> [Int] -> Word32 -> Int -> J.Value
write instructions address before value size = J.object
  [ "address" .= address, "before" .= before, "value" .= value, "size" .= size, "instructions" .= instructions, "core" .= (0 :: Int), "pc" .= (0 :: Int) ]

sites :: [(String, Word32)]
sites =
  [ ("stage-entry", 0xd4dd2c), ("engine-kind", 0xbfa234), ("frame-snapshot", 0x61ceac), ("row-availability", 0xd52684)
  , ("availability-return", 0xbfa914), ("initial-row", 0xd588b8), ("initial-row-return", 0xbfaa3c), ("engine-notify", 0xd5b350)
  , ("special-post", 0xd42a64) ]

configJson :: [(String, Word32)] -> [(Word32, Word32)] -> J.Value
configJson traced written = J.object
  [ "trace_sites" .= [J.object ["address" .= hexText address, "label" .= label] | (label, address) <- traced]
  , "write_ranges" .= [J.object ["start" .= hexText start, "end" .= hexText end] | (start, end) <- written]
  , "limit" .= (100 :: Int) ]

ranges :: [(Word32, Word32)]
ranges = [(0x93eb74, 0x944440), (0x9571d0, 0x957600), (0x1467580, 0x1467588)]

blockHex :: [(Int, Int)] -> String
blockHex changes = concat [let byte = maybe 0 id (lookup offset changes) in pad (showHex byte "") | offset <- [0 .. 0x42f]]
 where
  pad digits = replicate (2 - length digits) '0' ++ digits

data ReceiptSpec = ReceiptSpec {hits :: [J.Value], writes :: [J.Value], after :: [(Int, Int)], configSha :: String, datSha :: String}

baseline :: ReceiptSpec
baseline = ReceiptSpec
  { hits =
      [ hit "stage-entry" 100 0xca46c4 [0xe, 1, 0x1d, 0]
      , hit "engine-kind" 110 0xbf95d4 [0xe, 1, 0x1d, 0]
      , hit "engine-notify" 120 0xbface4 [0xe, 1, 0x1d, 5]
      , hit "row-availability" 130 0xbfa914 [0x104, 0, 0, 0]
      , hit "row-availability" 131 0xd53ab8 [0x104, 6, 0, 0]
      , hit "availability-return" 140 0x61ce00 [2, 0, 0, 0]
      , hit "initial-row" 150 0xbfaa3c [0xe, 1, 0x104, 0]
      , hit "initial-row-return" 160 0x61d520 [0x7ffffffe, 0, 0, 0]
      , hit "frame-snapshot" 170 0xbf95ec [1, 0, 0, 0]
      , hit "special-post" 200 0xca46fc [0xe, 1, 0x1d, 0]
      , hit "initial-row" 300 0xd430cc [0xf, 1, 0x104, 0]
      ]
  , writes =
      [ write 50 0x93eb74 [0, 0, 0, 0] 9 4
      , write 125 0x9571f0 [0, 0, 0, 0] 2 4
      , write 171 0x93eba0 [0, 0, 0, 0] 1 4
      , write 172 0x943190 [0, 0] 1 2
      , write 250 0x9571f0 [2, 0, 0, 0] 0 4
      ]
  , after = []
  , configSha = "config-sha"
  , datSha = C.datSha256
  }

receiptJson :: ReceiptSpec -> J.Value
receiptJson spec = J.object
  [ "inputs" .= J.object ["config_sha256" .= configSha spec, "dat_sha256" .= datSha spec]
  , "menu_globals" .= J.object ["address" .= ("0x9571d0" :: String), "before" .= blockHex [], "after" .= blockHex (after spec)]
  , "trace_hits" .= hits spec
  , "watch" .= J.object ["enabled" .= True, "violation" .= J.Null, "ranges" .= [[start, end] | (start, end) <- ranges], "records" .= writes spec]
  ]

pushEvent :: [C.ExpectedEvent]
pushEvent = [C.ExpectedEvent True (0xe, 1, 0x1d)]

extractEvents :: J.Value -> [C.ExpectedEvent] -> ReceiptSpec -> Either String [Maybe C.Case]
extractEvents config events spec = do
  parsedConfig <- decode config
  receipt <- decode (receiptJson spec)
  C.extract "config-sha" parsedConfig events receipt

extractWith :: J.Value -> ReceiptSpec -> Either String C.Case
extractWith config spec = extractEvents config pushEvent spec >>= \windows -> case windows of
  [Just one] -> Right one
  _ -> Left "expected one case"

-- | A second press in the same receipt: a kind 4 window from consumer 101 whose consumer restores
-- the block, with a property write in the engine.
secondWindow :: [J.Value]
secondWindow =
  [ hit "stage-entry" 400 0xca4f10 [4, 1, 1, 0]
  , hit "engine-notify" 410 0xbf9fe0 [4, 1, 0x1d, 0x104]
  , hit "property-write" 415 0xbf9b00 [0x285, 9, 0, 0]
  , hit "frame-snapshot" 420 0xbf95ec [1, 0, 0, 0]
  , hit "rollback-restore" 430 0xca4f40 [0, 0, 0, 0]
  , hit "initial-row" 500 0xd430cc [0xf, 1, 0x104, 0]
  ]

caseExtraction :: IO ()
caseExtraction = do
  let config = configJson sites ranges
      extractSpec = extractWith config
  extracted <- either fail pure (extractSpec baseline)
  check "event from the stage entry" (C.caseEvent extracted == (0xe, 1, 0x1d, 0))
  let zeros = B.replicate 0x430 0
      written = B.take 0x20 zeros <> B.singleton 2 <> B.drop 0x21 zeros
  check "service calls in instruction order with the block at each"
    ( C.caseCalls extracted
        == [ C.ServiceCall (C.CallNotify (0xe, 1, 0x1d, 5)) zeros
           , C.ServiceCall (C.CallAvailability 0x104 0 2) written
           , C.ServiceCall (C.CallInitialRow 0xe 1 0x104 Nothing) written
           , C.ServiceCall (C.CallStore 1) written ] )
  check "the window's after block replays its writes" (B.index (C.caseAfter extracted) 0x20 == 2)
  check "an accepted window" (C.caseResult extracted == C.Accepted)
  check "snapshot writes in the areas, in order" (C.caseSnapshotWrites extracted == [(0x93eba0, 1)])
  check "no last-move writes" (null (C.caseLastMoveWrites extracted) && C.caseLastMoveBefore extracted == (Nothing, Nothing))
  let withoutPost = baseline {hits = filter (/= hit "special-post" 200 0xca46fc [0xe, 1, 0x1d, 0]) (hits baseline)}
  check "a window with neither verdict refuses" (isLeft (extractSpec withoutPost))
  check "another firmware refuses" (isLeft (extractSpec baseline {datSha = "00"}))
  moved <- either fail pure (extractSpec baseline {writes = writes baseline ++ [write 165 0x1467584 [1, 0, 0, 0] 0 4]})
  check "last-move writes and the word's prior value"
    (C.caseLastMoveWrites moved == [(C.LastMoveToken, 0)] && C.caseLastMoveBefore moved == (Nothing, Just 1))
  check "missing initial-row-return site refuses" (isLeft (extractWith (configJson (filter ((/= "initial-row-return") . fst) sites) ranges) baseline))
  check "uncovered last-move range refuses" (isLeft (extractWith (configJson sites (take 2 ranges)) baseline))
  check "another config refuses" (isLeft (extractSpec baseline {configSha = "other"}))
  check "a stage entry the events do not list refuses" (isLeft (extractSpec baseline {hits = hits baseline ++ [hit "stage-entry" 400 0xca46c4 [4, 1, 1, 0]]}))
  check "a stage entry other than the listed event refuses" (isLeft (extractEvents config [C.ExpectedEvent True (0xf, 1, 0x1d)] baseline))
  check "a stage entry from neither consumer refuses" (isLeft (extractSpec baseline {hits = hit "stage-entry" 100 0xca0100 [0xe, 1, 0x1d, 0] : drop 1 (hits baseline)}))
  check "an after block differing from the replay of every block write refuses" (isLeft (extractSpec baseline {after = [(0x20, 2)]}))
  check "a block write over other bytes refuses" (isLeft (extractSpec baseline {writes = [write 125 0x9571f0 [7, 0, 0, 0] 2 4]}))
  check "a block write before the stage entry refuses" (isLeft (extractSpec baseline {writes = write 90 0x9571f4 [0, 0, 0, 0] 1 4 : writes baseline}))
  check "an availability state outside 0..3 refuses"
    (isLeft (extractSpec baseline {hits = [if h == hit "availability-return" 140 0x61ce00 [2, 0, 0, 0] then hit "availability-return" 140 0x61ce00 [4, 0, 0, 0] else h | h <- hits baseline]}))
  check "Rust case text" ("result: EngineResult::Accepted" `isInfixOf` C.rustCases [("push", "r", "c", extracted)])
  let tracedRestore = configJson (sites ++ [("rollback-restore", 0x61d3a8), ("property-write", 0x61c91c)]) ranges
      twoPresses = baseline {hits = hits baseline ++ secondWindow, writes = writes baseline ++ [write 412 0x9571f0 [0, 0, 0, 0] 5 4, write 431 0x9571f0 [5, 0, 0, 0] 0 4]}
      bothEvents = [C.ExpectedEvent True (0xe, 1, 0x1d), C.ExpectedEvent True (4, 1, 1)]
  windows <- either fail pure (extractEvents tracedRestore bothEvents twoPresses)
  case windows of
    [Just first, Just second] -> do
      check "the first window's verdict ignores the second's restore" (C.caseResult first == C.Accepted)
      check "a window ended by its consumer's rollback restore is rejected" (C.caseResult second == C.Rejected)
      check "a later window starts from the block replayed to its stage entry" (C.caseBefore second == zeros)
      check "a rejected window's after block replays its own writes" (B.index (C.caseAfter second) 0x20 == 5)
      check "a property write in the engine is a call"
        (map C.serviceCall (C.caseCalls second) == [C.CallNotify (4, 1, 0x1d, 0x104), C.CallPropertyWrite 0x285 9 0, C.CallStore 1])
      check "Rust text of a rejected case with a property write"
        (all (`isInfixOf` C.rustCases [("second", "r", "c", second)]) ["result: EngineResult::Rejected", "Expected::PropertyWrite { property: PropertyId::new(0x285), value: RowIndex::new(0x9), flags: 0x0 }"])
    _ -> fail "two presses give two cases"
  marked <- either fail pure (extractEvents tracedRestore [C.ExpectedEvent True (0xe, 1, 0x1d), C.ExpectedEvent False (4, 1, 1)] twoPresses)
  check "a window marked as a fallback class is no case" (case marked of [Just _, Nothing] -> True; _ -> False)
  check "a second window with no verdict refuses"
    (isLeft (extractEvents tracedRestore bothEvents twoPresses {hits = filter (/= hit "rollback-restore" 430 0xca4f40 [0, 0, 0, 0]) (hits twoPresses)}))
  check "events parse with and without 0x, and with the fallback mark"
    (C.parseEvents "0xe,1,1d;-1,0x3f,0x17" == Right [C.ExpectedEvent True (0xe, 1, 0x1d), C.ExpectedEvent False (1, 0x3f, 0x17)])
  check "an event with two words refuses" (isLeft (C.parseEvents "4,1"))
