{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}

-- | The owned menu engine's 'Tree' and record side table, as Rust expressions, from the menu
-- tables JSON of "Replacement.ModalRuntime.MenuTables".
module Replacement.ModalRuntime.MenuEngineTree
  ( Address (..)
  , TablesDocument (..)
  , RegistryEntry (..)
  , TableNode (..)
  , TableRow (..)
  , RowChild (..)
  , PackageOverlay (..)
  , parsePackagePlan
  , StockArrays (..)
  , parseStockArrays
  , LinkedValues (..)
  , Composed (..)
  , composePackage
  , TableLabel (..)
  , Generated (..)
  , image4Pin
  , stringsPin
  , generate
  , generateComposed
  , generateSharedRows
  ) where

import Control.Monad (forM, forM_, unless, when)
import Data.Aeson ((.:), (.:?))
import qualified Data.Aeson as J
import qualified Data.Aeson.Types as J
import Data.Char (toLower)
import Data.List (find, intercalate, isInfixOf, isPrefixOf)
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import Numeric (readHex, showHex)

image4Pin :: String
image4Pin = "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16"

stringsPin :: String
stringsPin = "68ea4d03b50267f0adbb03f37662d81ae0b4cc41658c4a8663b2209e75ce3e63"

newtype Address = Address Word32 deriving (Eq, Ord, Show)

data RegistryEntry = RegistryEntry {registrySlot :: Word32, registryAddress :: Maybe Address} deriving (Eq, Show)

-- | A row's child: none or a node of the tables.
data RowChild = LeafChild | NodeChild Address deriving (Eq, Ord, Show)

data TableRow = TableRow {rowToken :: Word32, rowChild :: RowChild} deriving (Eq, Ord, Show)

data TableLabel = TableLabel {labelPreview :: Word32, labelList :: Word32, labelHelp :: Word32, labelName :: Word32}
  deriving (Eq, Show)

data TableNode = TableNode
  { nodeAddress :: Address
  , nodeId :: Word32
  , nodeType :: Word32
  , nodeClass :: Word32
  , nodeRowsPerPage :: Word32
  , nodeNoWrap :: Word32
  , nodeNoAvailability :: Word32
  , nodeRemember :: Word32
  , nodeParent :: Maybe Address
  , nodeWord10 :: Word32
  , nodeRows :: Maybe [TableRow]
  , nodeLabels :: Maybe [TableLabel]
  }
  deriving (Eq, Show)

data TablesDocument = TablesDocument
  { documentImage4 :: String
  , documentStrings :: String
  , documentRegistry :: [RegistryEntry]
  , documentNodes :: [TableNode]
  }
  deriving (Eq, Show)

hexWord :: String -> J.Parser Word32
hexWord text = case text of
  '0' : 'x' : digits | [(value, "")] <- readHex digits -> pure value
  _ -> fail ("not a hex word: " ++ text)

address :: String -> J.Parser Address
address text = Address <$> hexWord text

-- | A walk is a list, null, or an object naming why it is unresolved; the last refuses.
walkOf :: (J.Value -> J.Parser a) -> J.Value -> J.Parser (Maybe [a])
walkOf item value = case value of
  J.Null -> pure Nothing
  J.Array _ -> Just <$> (mapM item =<< J.parseJSON value)
  _ -> fail "unresolved walk"

instance J.FromJSON TablesDocument where
  parseJSON = J.withObject "menu tables" $ \fields -> do
    schema <- fields .: "schema"
    unless (schema == (1 :: Int)) (fail "menu tables schema is not 1")
    inputs <- fields .: "inputs"
    TablesDocument
      <$> inputs .: "image4_sha256"
      <*> inputs .: "strings_sha256"
      <*> (mapM registryEntry =<< fields .: "registry")
      <*> (mapM tableNode =<< fields .: "nodes")
   where
    registryEntry = J.withObject "registry slot" $ \slot -> do
      unresolved <- slot .:? "unresolved"
      when (unresolved /= (Nothing :: Maybe String)) (fail "unreadable registry slot")
      RegistryEntry <$> slot .: "id" <*> (traverse address =<< slot .: "address")
    tableNode = J.withObject "node" $ \node -> do
      at <- address =<< node .: "address"
      unresolved <- node .:? "unresolved"
      when (unresolved /= (Nothing :: Maybe String)) (fail ("unresolved node " ++ show at))
      TableNode at
        <$> node .: "id"
        <*> node .: "type"
        <*> node .: "property_or_class"
        <*> node .: "kind"
        <*> node .: "word4"
        <*> node .: "word5"
        <*> node .: "flag"
        <*> (traverse address =<< node .: "parent")
        <*> node .: "word10"
        <*> (walkOf tableRow =<< node .: "rows")
        <*> (walkOf tableLabel =<< node .: "labels")
    tableRow = J.withObject "row" $ \row -> TableRow <$> row .: "row" <*> (maybe LeafChild NodeChild <$> (traverse address =<< row .: "child"))
    tableLabel = J.withObject "label" $ \label -> do
      let string key = (hexWord =<<) . (.: "id") =<< label .: key
      TableLabel <$> string "preview_icon" <*> string "list_icon" <*> string "help" <*> string "name"

-- | Rust items: the tree text carries its identity; the records and labels texts name it.
data Generated = Generated
  { generatedTree :: String
  , generatedRecords :: String
  , generatedLabels :: String
  , generatedIdentity :: String
  }
  deriving (Eq, Show)

-- | The output section the RAM-push engine region collects (`menu/recipe_bank_ram_engine.ld`).
engineSection :: String
engineSection = "#[link_section = \".menu_engine.rodata\"]"

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

identityBytes :: String -> String
identityBytes identity = "TreeIdentity([" ++ intercalate ", " ["0x" ++ pair | pair <- pairs identity] ++ "])"
 where
  pairs (high : low : more) = [high, low] : pairs more
  pairs _ = []

flag :: String -> String -> String -> Word32 -> Either String String
flag what clear set value = case value of
  0 -> Right clear
  1 -> Right set
  _ -> Left (what ++ " is neither 0 nor 1: " ++ show value)

registrySlots :: Word32
registrySlots = 0x86

-- | The first argument hashes the tree body; the identity is its lowercase hex SHA-256.
generate :: (String -> String) -> String -> TablesDocument -> Either String Generated
generate digest tablesSha document = generateWith SeparateRows [] digest tablesSha document

-- | The tables with the installed package, whose linked arrays the tree names by symbol.
generateComposed :: (String -> String) -> String -> Composed -> Either String Generated
generateComposed digest tablesSha composed = generateWith SeparateRows (composedLinked composed) digest tablesSha (composedDocument composed)

generateSharedRows :: (String -> String) -> String -> Composed -> Either String Generated
generateSharedRows digest tablesSha composed = generateWith SharedRows (composedLinked composed) digest tablesSha (composedDocument composed)

data RowLayout = SeparateRows | SharedRows

generateWith :: RowLayout -> [(Address, LinkedValues)] -> (String -> String) -> String -> TablesDocument -> Either String Generated
generateWith layout linked digest tablesSha document = do
  unless (documentImage4 document == image4Pin) (Left "menu tables name another image 4")
  unless (documentStrings document == stringsPin) (Left "menu tables name another strings slot")
  unless (map registrySlot (documentRegistry document) == [0 .. registrySlots - 1]) (Left "registry is not slots 0..0x85 in order")
  let nodes = documentNodes document
      refs = M.fromList (zip (map nodeAddress nodes) [0 :: Int ..])
      refOf what (Address at) = maybe (Left (what ++ " " ++ hex at ++ " is not a decoded node")) Right (M.lookup (Address at) refs)
      rowOwners = case layout of
        SeparateRows -> M.empty
        SharedRows -> M.fromListWith min
          [(rows, index) | (index, node) <- zip [0 :: Int ..] nodes, Just rows <- [nodeRows node],
                           lookup (nodeAddress node) linked == Nothing]
  when (M.size refs /= length nodes) (Left "duplicate node address")
  when (length nodes > 0xffff) (Left "more nodes than NodeRef holds")
  forM_ linked (\(at, _) -> refOf "linked values node" at)
  nodeLines <- forM (zip [0 :: Int ..] nodes) $ \(index, node) -> do
    let Address at = nodeAddress node
    when (nodeRowsPerPage node == 0) (Left ("node " ++ hex at ++ " has zero rows per page"))
    when (nodeWord10 node > 0xffff) (Left ("node " ++ hex at ++ " word 10 exceeds a halfword"))
    wrap <- flag "word4" "Wrap::Wraps" "Wrap::Stops" (nodeNoWrap node)
    availability <- flag "word5" "Availability::Queried" "Availability::Fixed" (nodeNoAvailability node)
    remember <- flag "flag" "Remember::Off" "Remember::On" (nodeRemember node)
    parent <- traverse (refOf "parent") (nodeParent node)
    let childText child = case child of
          LeafChild -> Right "RowChild::Leaf"
          NodeChild at' -> (\c -> "RowChild::Node(NodeRef::new(" ++ show c ++ "))") <$> refOf "row child" at'
        linkedValues = lookup (nodeAddress node) linked
    rows <- case linkedValues of
      Just _ -> Right Nothing
      Nothing -> traverse (mapM (\row -> (,) (rowToken row) <$> childText (rowChild row))) (nodeRows node)
    let rowText (token, child) = "Row { token: RowToken::new(" ++ hex token ++ "), child: " ++ child ++ " }"
        owner = maybe index (\stockRows -> M.findWithDefault index stockRows rowOwners) (nodeRows node)
        rowsName = "MENU_ENGINE_ROWS_" ++ show owner
        rowsItem
          | owner == index = fmap (\items -> [engineSection, "static " ++ rowsName ++ ": [Row; " ++ show (length items) ++ "] = [" ++ intercalate ", " (map rowText items) ++ "];"]) rows
          | otherwise = Nothing
        valuesText = case (linkedValues, rows) of
          (Just values, _) -> "Values::Linked(unsafe { &" ++ linkedSymbol values ++ " })"
          (Nothing, Just _) -> "Values::Rows(&" ++ rowsName ++ ")"
          (Nothing, Nothing) -> "Values::Null"
        nodeText =
          "    Node { id: NodeId::new(" ++ hex (nodeId node) ++ "), node_type: NodeType::new(" ++ hex (nodeType node)
            ++ "), class: MenuClass::new(" ++ hex (nodeClass node) ++ "), rows_per_page: RowsPerPage::new(" ++ hex (nodeRowsPerPage node)
            ++ "), wrap: " ++ wrap ++ ", availability: " ++ availability ++ ", remember: " ++ remember
            ++ ", parent: " ++ maybe "None" (\p -> "Some(NodeRef::new(" ++ show p ++ "))") parent
            ++ ", word10: NodeWord10::new(" ++ hex (nodeWord10 node) ++ "), values: " ++ valuesText
            ++ " }, // " ++ hex at
    pure (maybe [] id rowsItem, nodeText)
  registryLines <- forM (documentRegistry document) $ \entry -> case registryAddress entry of
    Nothing -> Right ("        None, // " ++ hex (registrySlot entry))
    Just at -> (\ref -> "        Some(NodeRef::new(" ++ show ref ++ ")), // " ++ hex (registrySlot entry)) <$> refOf "registry slot" at
  let header =
        [ "// Generated by //replacement/modal_runtime:menu-engine-tree from menu tables sha256 " ++ map toLower tablesSha
        , "// (image 4 sha256 " ++ image4Pin ++ "); not for redistribution." ]
      externs =
        [ "unsafe extern \"C\" { static " ++ linkedSymbol values ++ ": [u32; " ++ show (linkedWords values) ++ "]; }"
        | values <- foldr (\(_, values) seen -> if values `elem` seen then seen else values : seen) [] linked ]
      body = unlines
        ( header
            ++ externs
            ++ concatMap fst nodeLines
            ++ [engineSection, "static MENU_ENGINE_NODES: [Node; " ++ show (length nodes) ++ "] = ["] ++ map snd nodeLines ++ ["];"]
            ++ [engineSection, "static TREE: Tree = Tree {", "    nodes: &MENU_ENGINE_NODES,", "    registry: ["] ++ registryLines ++ ["    ],", "};"] )
      identity = digest body
      tree = case reverse (lines body) of
        closing : rest -> unlines (reverse rest ++ ["    identity: " ++ identityBytes identity ++ ",", closing])
        [] -> body
      records = unlines
        ( header
            ++ [engineSection, "static MENU_ENGINE_RECORDS: [RecordAddress; " ++ show (length nodes) ++ "] = ["]
            ++ ["    RecordAddress::new(" ++ hex at ++ "), // " ++ show index | (index, TableNode {nodeAddress = Address at}) <- zip [0 :: Int ..] nodes]
            ++ ["];", engineSection, "static RECORDS: RecordTable = RecordTable { tree: " ++ identityBytes identity ++ ", records: &MENU_ENGINE_RECORDS };"] )
      labelText label =
        "Label { preview_icon: StringId::new(" ++ hex (labelPreview label) ++ "), list_icon: StringId::new(" ++ hex (labelList label)
          ++ "), help: StringId::new(" ++ hex (labelHelp label) ++ "), name: StringId::new(" ++ hex (labelName label) ++ ") }"
      labels = unlines
        ( header
            ++ ["// Labels by NodeRef of the tree " ++ identity ++ "."]
            ++ ["static LABELS: [Option<&[Label]>; " ++ show (length nodes) ++ "] = ["]
            ++ ["    " ++ maybe "None" (\items -> "Some(&[" ++ intercalate ", " (map labelText items) ++ "])") (nodeLabels node) ++ ", // " ++ hex at
               | node@TableNode {nodeAddress = Address at} <- nodes]
            ++ ["];"] )
  pure (Generated tree records labels identity)

-- | A values array the bank image links and the tree names by symbol.
data LinkedValues = LinkedValues {linkedSymbol :: String, linkedWords :: Int} deriving (Eq, Show)

-- | SELECT CUSTOM SETTING's values, `rb_select_values` in menu/recipe_bank_actions.c:
-- `2 * (RB_UI_SELECT_ROWS + 1)` words, tokens 0x60..0x67 with child 0, then the terminator.
selectValues :: LinkedValues
selectValues = LinkedValues "rb_select_values" 18

selectRows :: [TableRow]
selectRows = [TableRow (0x60 + k) LeafChild | k <- [0 .. 7]]

-- | The header whose values array is `selectValues` (BuildRecipeBank's `selectNode`).
selectHeaderRole :: String
selectHeaderRole = "select list node header"

-- | The installed package from the recipe-bank builder's `bank-plan.json`: the overlay node whose
-- `+0x20` values pointer it writes with the arrays it writes for it, the node headers it writes,
-- its registry writes, and every word array it writes.
data PackageOverlay = PackageOverlay
  { overlayNode :: Address
  , overlayRows :: [(Word32, Maybe Address)]
  , overlayLabels :: [TableLabel]
  , overlayHeaders :: [(String, Address, [Word32])]
  , overlayRegistry :: [(Word32, Address)]
  , overlayWrites :: [(Word32, [Word32])]
  }
  deriving (Eq, Show)

-- | Little-endian words of a hex byte string.
hexWords :: String -> Either String [Word32]
hexWords text = case splitAt 8 text of
  ([], []) -> Right []
  (chunk, rest) | length chunk == 8, Just bytes <- mapM byte (pairsOf chunk) ->
    (sum [fromIntegral b * 256 ^ i | (i, b) <- zip [0 :: Int ..] bytes] :) <$> hexWords rest
  _ -> Left "plan bytes are not whole hex words"
 where
  byte pair = case readHex pair of [(value, "")] -> Just (value :: Integer); _ -> Nothing
  pairsOf (high : low : more) = [high, low] : pairsOf more
  pairsOf _ = []

registryBase :: Word32
registryBase = 0x0081babc

parsePackagePlan :: J.Value -> Either String PackageOverlay
parsePackagePlan = J.parseEither $ J.withObject "bank plan" $ \plan -> do
  writes <- plan .: "writes"
  let roleOf write = J.parseMaybe (.: "role") write :: Maybe String
      byRole role = [write | write <- writes, roleOf write == Just role]
      single role = case byRole role of
        [write] -> pure write
        _ -> fail ("bank plan needs exactly one write with role " ++ role)
      fields write = do
        at <- write .: "address" >>= \text -> maybe (fail "write address is not decimal") pure (decimal text)
        bytes <- write .: "new" >>= either fail pure . hexWords
        pure (at, bytes)
      decimal text = case reads text of [(value, "")] | value <= toInteger (maxBound :: Word32) -> Just (fromInteger value :: Word32); _ -> Nothing
      wordWrites = [write | write <- writes, Just text <- [J.parseMaybe (.: "new") write], length (text :: String) `mod` 8 == 0]
  (pointerAt, pointer) <- single "parent node +0x20 values pointer" >>= fields
  (valuesAt, values) <- single "parent values array with the two items" >>= fields
  (_, labelWords) <- single "parent labels array with the two items" >>= fields
  unless (pointer == [valuesAt]) (fail "the values pointer write does not name the values array write")
  rows <- either fail pure (valueRows values)
  labels <- either fail pure (labelRecords labelWords)
  headers <- forM [(role, write) | write <- writes, Just role <- [roleOf write], "node header" `isInfixOf` role] $ \(role, write) -> do
    (at, header) <- fields write
    when (length header < 11) (fail ("node header at " ++ hex at ++ " is shorter than 11 words"))
    pure (role, Address at, take 11 header)
  registry <- forM [write | write <- writes, Just role <- [roleOf write], "registry entry" `isPrefixOf` role] $ \write -> do
    (at, entry) <- fields write
    let slot = (at - registryBase) `div` 4
    unless (at >= registryBase && (at - registryBase) `mod` 4 == 0 && slot < registrySlots) (fail ("registry write at " ++ hex at ++ " is not a slot"))
    case entry of
      [node] -> pure (slot, Address node)
      _ -> fail ("registry write at " ++ hex at ++ " is not one word")
  arrays <- mapM fields wordWrites
  pure (PackageOverlay (Address (pointerAt - 0x20)) rows labels headers registry arrays)
 where
  valueRows (0x7ffffffe : 0 : _) = Right []
  valueRows (token : child : more) = ((token, if child == 0 then Nothing else Just (Address child)) :) <$> valueRows more
  valueRows _ = Left "plan values array has no terminator"
  labelRecords (0xffffffff : 0xffffffff : 0xffffffff : 0xffffffff : _) = Right []
  labelRecords (preview : list : help : name : more) = (TableLabel preview list help name :) <$> labelRecords more
  labelRecords _ = Left "plan labels array has no terminator"

-- | The stock nodes' arrays by the addresses their headers name, from the menu tables JSON.
data StockArrays = StockArrays {stockValues :: M.Map Address [TableRow], stockLabelArrays :: M.Map Address [TableLabel]}
  deriving (Eq, Show)

parseStockArrays :: J.Value -> Either String StockArrays
parseStockArrays = J.parseEither $ J.withObject "menu tables" $ \fields -> do
  nodes <- fields .: "nodes"
  pairs <- forM nodes $ J.withObject "node" $ \node -> do
    unresolved <- node .:? "unresolved"
    case unresolved :: Maybe String of
      Just _ -> pure (Nothing, Nothing)
      Nothing -> do
        valuesAt <- traverse address =<< node .:? "values_address"
        labelsAt <- traverse address =<< node .:? "labels_address"
        rows <- J.explicitParseField (walkOf tableRow) node "rows"
        labels <- J.explicitParseField (walkOf tableLabel) node "labels"
        pure ((,) <$> valuesAt <*> rows, (,) <$> labelsAt <*> labels)
  pure (StockArrays (M.fromList [entry | (Just entry, _) <- pairs]) (M.fromList [entry | (_, Just entry) <- pairs]))
 where
  tableRow = J.withObject "row" $ \row -> TableRow <$> row .: "row" <*> (maybe LeafChild NodeChild <$> (traverse address =<< row .: "child"))
  tableLabel = J.withObject "label" $ \label -> do
    let string key = (hexWord =<<) . (.: "id") =<< label .: key
    TableLabel <$> string "preview_icon" <*> string "list_icon" <*> string "help" <*> string "name"

-- | The tables as stock sees them with the package installed, and the package arrays the tree names
-- by symbol.
data Composed = Composed {composedDocument :: TablesDocument, composedLinked :: [(Address, LinkedValues)]}
  deriving (Eq, Show)

-- | The overlay node's rows and labels become the package's, whose prefix must be the node's own;
-- the package's node headers join the nodes and its registry writes the registry. Each header's
-- arrays are the plan's writes at the addresses it names, else the stock arrays there; the select
-- list's values are `selectValues`. Every row child must be a decoded node or a package header.
composePackage :: PackageOverlay -> StockArrays -> TablesDocument -> Either String Composed
composePackage overlay arrays document = do
  let nodes = documentNodes document
      packageAt = M.fromList [(at, ()) | (_, at, _) <- overlayHeaders overlay]
      known = M.union (M.fromList [(nodeAddress node, ()) | node <- nodes]) packageAt
      childOf Nothing = Right LeafChild
      childOf (Just at@(Address raw))
        | M.member at known = Right (NodeChild at)
        | otherwise = Left ("package row child " ++ hex raw ++ " names no node")
      wordsAt at = case [drop (fromIntegral ((at - start) `div` 4)) values | (start, values) <- overlayWrites overlay, at >= start, (at - start) `mod` 4 == 0, fromIntegral ((at - start) `div` 4) < length values] of
        (values : _) -> Just values
        [] -> Nothing
      planRows values = case values of
        0x7ffffffe : 0 : _ -> Right []
        token : child : more -> (:) <$> (TableRow token <$> childOf (if child == 0 then Nothing else Just (Address child))) <*> planRows more
        _ -> Left "a package values array has no terminator"
      planLabels values = case values of
        0xffffffff : 0xffffffff : 0xffffffff : 0xffffffff : _ -> Just []
        preview : list : help : name : more -> (TableLabel preview list help name :) <$> planLabels more
        _ -> Nothing
  target <- case [node | node <- nodes, nodeAddress node == overlayNode overlay] of
    [node] -> Right node
    _ -> Left "the package overlay names no decoded node"
  stockRows <- maybe (Left "the overlay node has no decoded rows") Right (nodeRows target)
  stockLabels <- maybe (Left "the overlay node has no decoded labels") Right (nodeLabels target)
  let (prefix, appended) = splitAt (length stockRows) (overlayRows overlay)
  unless (map (\row -> (rowToken row, childAddress (rowChild row))) stockRows == prefix)
    (Left "the package's rows do not begin with the node's decoded rows")
  unless (take (length stockLabels) (overlayLabels overlay) == stockLabels)
    (Left "the package's labels do not begin with the node's decoded labels")
  appendedRows <- mapM (\(token, child) -> TableRow token <$> childOf child) appended
  let composed = target {nodeRows = Just (stockRows ++ appendedRows), nodeLabels = Just (overlayLabels overlay)}
  packaged <- forM (overlayHeaders overlay) $ \(role, at@(Address raw), header) -> case header of
    [ident, type_, class_, rows, noWrap, noAvailability, remember, parent, valuesAt, labelsAt, word10] -> do
      parentAt <- if parent == 0 then Right Nothing else (\child -> case child of NodeChild p -> Just p; LeafChild -> Nothing) <$> childOf (Just (Address parent))
      (values, linkedHere) <-
        if valuesAt == 0
          then Right (Nothing, [])
          else case wordsAt valuesAt of
            Just values -> (\rows' -> (Just rows', [])) <$> planRows values
            Nothing -> case M.lookup (Address valuesAt) (stockValues arrays) of
              Just stockArrayRows -> Right (Just stockArrayRows, [])
              Nothing
                | role == selectHeaderRole -> Right (Just selectRows, [(at, selectValues)])
                | otherwise -> Left ("package node " ++ hex raw ++ " names values " ++ hex valuesAt ++ " that neither the plan nor the stock tables hold")
      let labels = if labelsAt == 0 then Nothing else maybe (M.lookup (Address labelsAt) (stockLabelArrays arrays)) Just (wordsAt labelsAt >>= planLabels)
      pure (TableNode at ident type_ class_ rows noWrap noAvailability remember parentAt word10 values labels, linkedHere)
    _ -> Left ("node header at " ++ hex raw ++ " is not 11 words")
  when (any (\(_, at, _) -> any ((== at) . nodeAddress) nodes) (overlayHeaders overlay)) (Left "a package node header is at a decoded node's address")
  let registry =
        [ maybe entry (\(_, at) -> entry {registryAddress = Just at}) (find ((== registrySlot entry) . fst) (overlayRegistry overlay))
        | entry <- documentRegistry document ]
  forM_ (overlayRegistry overlay) $ \(slot, at@(Address raw)) ->
    unless (M.member at known) (Left ("registry slot " ++ hex slot ++ " names " ++ hex raw ++ ", no node"))
  pure Composed
    { composedDocument = document
        { documentRegistry = registry
        , documentNodes = [if nodeAddress node == overlayNode overlay then composed else node | node <- nodes] ++ map fst packaged }
    , composedLinked = concatMap snd packaged }
 where
  childAddress child = case child of
    LeafChild -> Nothing
    NodeChild at -> Just at
