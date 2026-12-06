{-# LANGUAGE OverloadedStrings #-}
module Replacement.Saclac.OwnerCompare
  ( Image, Receipt, bindImage, bindReleaseImage, verifySections, compareOwner, capturePlan
  , CallbackCell(..), callbackCells
  , describeLayout, describeWords, describeFields, bindingSummary
  ) where

import ArmElf
import Control.Monad (unless)
import Control.Monad.Trans.Class (lift)
import Control.Monad.Trans.Except (ExceptT(..), throwE)
import qualified Crypto.Hash.SHA256 as SHA
import Data.Aeson (FromJSON(..), Value, object, withObject, (.:), (.:?), (.=))
import Data.Bits (shiftL, testBit)
import qualified Data.ByteString as B
import qualified Data.IntSet as I
import Data.List (group, intercalate, isSuffixOf, nub, sort, sortOn)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Maybe (mapMaybe)
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.Saclac.OwnerLayout
import Replacement.Saclac.OwnerRelease (ReleaseReceipt(..), proveTuples, verifyReleaseLayout)

data Image = Image
  { imageElf :: Elf
  , imageOwner :: Symbol
  , imageReady :: Symbol
  , imageLayout :: LayoutRoot
  , imageBinding :: LayoutBinding
  }

data Receipt = Receipt
  { receiptElf :: String
  , receiptSnapshot :: String
  , receiptBridge :: String
  , receiptPriorBridge :: Maybe String
  }

instance FromJSON Receipt where
  parseJSON = withObject "OWNER capture receipt" $ \row -> Receipt
    <$> row .: "elf_sha256" <*> row .: "snapshot_sha256" <*> row .: "bridge_sha256" <*> row .:? "prior_bridge_sha256"

data Target = Owned [String] Word32 | Stock deriving (Eq, Show)

data WordComparison = Normalized (Maybe Value) | RawStock

data VerifiedSections = VerifiedSections Elf Elf

data LayoutBinding = ByteIdentical | ReleaseProved ReleaseReceipt Int

bindingSummary :: Image -> Value
bindingSummary = bindingJson . imageBinding

bindingJson :: LayoutBinding -> Value
bindingJson ByteIdentical = object ["method" .= ("byte_identical_alloc_sections" :: String)]
bindingJson (ReleaseProved receipt count) = object
  ["method" .= ("identity_bound_release_layout" :: String), "verified_types" .= count,
   "release_layout_sha256" .= releaseLayoutHash receipt, "debug_elf_sha256" .= debugElfHash receipt]

bindImage :: VerifiedSections -> LayoutRoot -> Either String Image
bindImage (VerifiedSections elf sidecar) = bindLayout ByteIdentical elf sidecar

bindReleaseImage :: Maybe FilePath -> Elf -> Elf -> ReleaseReceipt -> B.ByteString -> LayoutRoot -> ExceptT String IO Image
bindReleaseImage compiler elf sidecar receipt transcript layout = do
  unless (sha256 (elfBytes elf) == releaseElfHash receipt) (throwE "layout receipt staged ELF digest differs")
  unless (sha256 (elfBytes sidecar) == debugElfHash receipt) (throwE "layout receipt debug ELF digest differs")
  unless (sha256 transcript == releaseLayoutHash receipt) (throwE "layout receipt compiler transcript digest differs")
  (count, tuples) <- ExceptT (pure (verifyReleaseLayout transcript layout))
  unless (null tuples) $ case (compiler, releaseRustcHash receipt) of
    (Just path, Just expected) -> do
      digest <- lift (sha256 <$> B.readFile path)
      unless (digest == expected) (throwE "release tuple compiler digest differs")
      ExceptT (proveTuples path tuples)
    _ -> throwE "release tuple layout requires OWNER_RUSTC and rustc_sha256 in the receipt"
  ExceptT (pure (bindLayout (ReleaseProved receipt count) elf sidecar layout))

bindLayout :: LayoutBinding -> Elf -> Elf -> LayoutRoot -> Either String Image
bindLayout method elf sidecar layout = do
  owner <- bind (ownerName layout) (ownerSize layout)
  ready <- bind (readyName layout) (readySize layout)
  unless (not (overlap owner ready)) (Left "readiness overlaps OWNER payload")
  pure (Image elf owner ready layout method)
 where
  bind name count = do
    symbol <- named elf name
    dwarfSymbol <- named sidecar name
    let sameAddress = case method of
          ByteIdentical -> symbolValue symbol == symbolValue dwarfSymbol
          ReleaseProved {} -> True
    unless (sameAddress && symbolSize symbol == fromIntegral count &&
      symbolSize dwarfSymbol == fromIntegral count && inAllocated elf symbol && inAllocated sidecar dwarfSymbol)
      (Left ("DWARF storage does not bind both ELF symbol tables: " ++ name))
    pure symbol
  overlap a b = begin a < end b && begin b < end a
  begin = toInteger . symbolValue
  end s = begin s + toInteger (symbolSize s)

verifySections :: Elf -> Elf -> Either String VerifiedSections
verifySections staged debug = do
  let allocated = sortOn sectionName . filter sectionAllocated . elfSections
      a = allocated staged
      b = allocated debug
      names = map sectionName
  unless (unique (names a) && unique (names b) && names a == names b) (Left "sidecar allocated section names differ or are ambiguous")
  mapM_ equalSection (zip a b)
  pure (VerifiedSections staged debug)
 where
  unique = all ((== 1) . length) . group . sort
  metadata section = (sectionType section, sectionFlags section, sectionAddress section, sectionSize section)
  content elf section = B.take (fromIntegral (sectionSize section)) (B.drop (fromIntegral (sectionOffset section)) (elfBytes elf))
  equalSection (a, b) = unless (metadata a == metadata b && (sectionType a == 8 || content staged a == content debug b))
    (Left ("sidecar allocated section differs: " ++ sectionName a))

inAllocated :: Elf -> Symbol -> Bool
inAllocated elf symbol = case symbolSection symbol of
  InSection i -> case drop i (elfSections elf) of
    section : _ -> sectionAllocated section && inside (sectionAddress section) (sectionSize section) (symbolValue symbol)
    [] -> False
  _ -> False

inside :: Word32 -> Word32 -> Word32 -> Bool
inside base width address = address >= base && address - base < width

named :: Elf -> String -> Either String Symbol
named elf name = one name [s | s <- elfSymbols elf, symbolName s == name, symbolSection s /= Undefined]

verifyCapture :: Image -> B.ByteString -> Receipt -> Either String ()
verifyCapture image captured receipt = do
  unless (receiptElf receipt == sha256 (elfBytes (imageElf image))) (Left "capture ELF digest differs")
  unless (receiptSnapshot receipt == sha256 captured) (Left "capture snapshot digest differs")
  unless (length (receiptBridge receipt) == 64 && all (`elem` ("0123456789abcdef" :: String)) (receiptBridge receipt)) (Left "capture bridge digest is malformed")

-- | A declared OWNER callback cell: its offset, field path and the staged symbols whose address it holds.
data CallbackCell = CallbackCell {cellOffset :: Int, cellField :: [String], cellSymbols :: [String]}

-- | Refuses unless the declared cells are exactly the layout's StockCallbackWord fields and each captured word
-- is the address of every symbol its cell declares.
callbackCells :: Image -> B.ByteString -> Receipt -> [CallbackCell] -> Either String (Value, Bool)
callbackCells image captured receipt cells = do
  verifyCapture image captured receipt
  layout <- snapshotLayout (imageLayout image) captured
  let found = M.fromList [(start (fieldSpan field), field) | field <- addresses layout, fieldType field == StockCallback]
      declared = M.fromList [(cellOffset cell, cell) | cell <- cells]
  unless (M.size declared == length cells) (Left "declared callback cells repeat an offset")
  let path = intercalate "."
      cellJson offset fieldPath' = object ["offset" .= offset, "field" .= path fieldPath']
      undeclared = [cellJson offset (fieldPath field) | (offset, field) <- M.toList found, fmap cellField (M.lookup offset declared) /= Just (fieldPath field)]
      absent = [cellJson offset (cellField cell) | (offset, cell) <- M.toList declared, fmap fieldPath (M.lookup offset found) /= Just (cellField cell)]
      address name = either (const Nothing) (Just . symbolValue) (named (imageElf image) name)
      miswired =
        [ object ["offset" .= offset, "field" .= path (cellField cell), "word" .= value
                 , "symbols" .= [object ["symbol" .= name, "address" .= address name] | name <- cellSymbols cell]]
        | (offset, cell) <- M.toList declared, Just field <- [M.lookup offset found]
        , let value = fromInteger (word captured (fieldSpan field)) :: Word32
        , null (cellSymbols cell) || any ((/= Just value) . address) (cellSymbols cell) ]
      equal = null undeclared && null absent && null miswired
  pure (object
    [ "verdict" .= (if equal then "equal" else "refused" :: String)
    , "elf_sha256" .= receiptElf receipt, "snapshot_sha256" .= receiptSnapshot receipt, "cells" .= M.size found
    , "undeclared_cells" .= undeclared, "absent_cells" .= absent, "wiring_mismatches" .= miswired
    ], equal)

capturePlan :: Elf -> String -> Either String Value
capturePlan elf name = do
  owner <- pick name ObjectSymbol
  initSymbol <- pick "initialize" FunctionSymbol
  dispatch <- pick "dispatch" FunctionSymbol
  let at = symbolValue initSymbol
      base = symbolValue dispatch
      count = symbolSize dispatch
  unless (at `mod` 4 == 0 && base `mod` 4 == 0 && count >= 8 && count `mod` 4 == 0) (Left "expected A32 initializer and dispatch")
  site <- one "A32 call from composition::dispatch to composition::initialize"
    [pc + 4 | delta <- [0,4 .. count - 8], let pc = base + delta, Just insn <- [wordAt elf pc],
      testBit insn 24, directBranchTarget pc insn == Just at]
  pure $ object ["elf_sha256" .= sha256 (elfBytes elf), "owner_address" .= symbolValue owner,
    "owner_bytes" .= symbolSize owner, "initialize" .= at, "initialize_return" .= site]
 where
  pick component kind = one ("composition::" ++ component)
    [s | s <- elfSymbols elf, symbolKind s == kind, inAllocated elf s,
      symbolName s == component || ("11composition" ++ show (length component) ++ component) `isSuffixOf` symbolName s]

compareOwner :: Image -> B.ByteString -> Receipt -> Image -> B.ByteString -> Receipt -> Either String (Value, Bool)
compareOwner old oldBytes oldReceipt new newBytes newReceipt = do
  verifyCapture old oldBytes oldReceipt
  verifyCapture new newBytes newReceipt
  unless (receiptBridge oldReceipt == receiptBridge newReceipt) (Left "capture bridge digests differ")
  a <- snapshotLayout (imageLayout old) oldBytes
  b <- snapshotLayout (imageLayout new) newBytes
  let addressLayout = map (\field -> (fieldSpan field, fieldType field)) . addresses
      byteLayoutsMatch = B.length oldBytes == B.length newBytes && addressLayout a == addressLayout b && padding a == padding b &&
        inactive a == inactive b && map fieldSpan (integers a) == map fieldSpan (integers b)
      values = fieldValues old a oldBytes new b newBytes
  if byteLayoutsMatch
    then compareBytes a b values
    else pure (object
      [ "verdict" .= ("refused" :: String), "mode" .= ("strict_bytes" :: String)
      , "error" .= ("old and new active DWARF layouts differ" :: String)
      , "old_layout_binding" .= bindingSummary old, "new_layout_binding" .= bindingSummary new
      , "field_values" .= values
      ], False)
 where
  compareBytes a b values = do
    let verdicts = map (compareWord a b) (addresses a)
        errors = [err | Left err <- verdicts]
        normalized = length [() | Right (Normalized _) <- verdicts]
        aliases = [row | Right (Normalized (Just row)) <- verdicts]
        raw = length [() | Right RawStock <- verdicts]
        paddingOffsets = concatMap spanOffsets (padding a)
        inactiveOffsets = concatMap spanOffsets (inactive a)
        atOld = B.index oldBytes
        atNew = B.index newBytes
        nonzeroNew = filter ((/= 0) . atNew) paddingOffsets
        nonzeroInactive = filter ((/= 0) . atNew) inactiveOffsets
        excludedPadding = filter ((/= 0) . atOld) paddingOffsets
        excludedInactive = filter ((/= 0) . atOld) inactiveOffsets
        ordinary = I.fromDistinctAscList [0 .. B.length oldBytes - 1]
          `I.difference` I.fromList (excludedPadding ++ excludedInactive ++ concatMap (spanOffsets . fieldSpan) (addresses a))
        changed = I.toAscList (I.filter (\i -> atOld i /= atNew i) ordinary)
        status = if null errors && null nonzeroNew && null nonzeroInactive && null changed then "equal" else "different" :: String
    pure (object
      [ "verdict" .= status, "mode" .= ("strict_bytes" :: String), "field_values" .= values
      , "old_elf_sha256" .= receiptElf oldReceipt, "new_elf_sha256" .= receiptElf newReceipt
      , "old_snapshot_sha256" .= receiptSnapshot oldReceipt, "new_snapshot_sha256" .= receiptSnapshot newReceipt
      , "bridge_sha256" .= receiptBridge oldReceipt, "prior_bridge_sha256" .= receiptPriorBridge oldReceipt
      , "old_layout_binding" .= bindingSummary old, "new_layout_binding" .= bindingSummary new
      , "compared_bytes" .= (I.size ordinary + 4 * raw)
      , "normalized_words" .= normalized, "raw_stock_words" .= raw
      , "changed_aliases" .= aliases
      , "padding_bytes" .= length excludedPadding, "padding_layout_bytes" .= length paddingOffsets
      , "excluded_padding" .= map spanJson (runs excludedPadding)
      , "nonzero_new_padding" .= map spanJson (runs nonzeroNew)
      , "inactive_bytes" .= length excludedInactive, "inactive_layout_bytes" .= length inactiveOffsets
      , "excluded_inactive" .= map spanJson (runs excludedInactive)
      , "nonzero_new_inactive" .= map spanJson (runs nonzeroInactive)
      , "changed_bytes" .= map spanJson (runs changed), "address_mismatches" .= errors
      , "old_layout" .= describeLayout a (imageOwner old) (imageReady old)
      , "new_layout" .= describeLayout b (imageOwner new) (imageReady new)
      , "plain_integer_owned_targets" .= (findIntegers "old" old oldBytes a ++ findIntegers "new" new newBytes b)
      ], status == "equal")
  compareWord oldLayout newLayout field =
    let area = fieldSpan field
        a = fromInteger (word oldBytes area)
        b = fromInteger (word newBytes area)
        pair = (resolveTyped (imageElf old) (imageOwner old) oldLayout area a,
                resolveTyped (imageElf new) (imageOwner new) newLayout area b)
        failure :: String -> Either Value WordComparison
        failure reason = Left (object ["field" .= fieldPath field, "offset" .= start (fieldSpan field),
          "old" .= a, "new" .= b, "reason" .= reason])
    in case pair of
      (Right (Owned xs xoff), Right (Owned ys yoff))
        | xoff == yoff && any (`elem` ys) xs ->
            Right (Normalized (if xs == ys then Nothing else Just (object
              ["field" .= fieldPath field, "offset" .= start (fieldSpan field), "target_offset" .= xoff,
               "old" .= xs, "new" .= ys])))
        | otherwise -> failure ("owned target differs: " ++ show xs ++ " vs " ++ show ys)
      (Right Stock, Right Stock) | a == b -> Right RawStock
                                 | otherwise -> failure "stock word differs"
      (Right _, Right _) -> failure "mixed ownership"
      (Left reason, _) -> failure ("old " ++ reason)
      (_, Left reason) -> failure ("new " ++ reason)

resolveTyped :: Elf -> Symbol -> Layout -> Span -> Word32 -> Either String Target
resolveTyped elf owner layout area address
  | S.member area (zeroSizedPointees layout) && toInteger address == toInteger (symbolValue owner) + toInteger (symbolSize owner) =
      Right (Owned [symbolName owner] (symbolSize owner))
  | otherwise = resolve elf address

fieldValues :: Image -> Layout -> B.ByteString -> Image -> Layout -> B.ByteString -> Value
fieldValues old a oldBytes new b newBytes = object
  [ "equal" .= (null mismatches && noDuplicates && null paddingDirty && null inactiveDirty)
  , "active_equal" .= (null mismatches && noDuplicates)
  , "ambiguous_paths" .= not noDuplicates, "differences" .= mismatches
  , "new_nonzero_padding" .= map spanJson paddingDirty, "new_nonzero_inactive" .= map spanJson inactiveDirty
  ]
 where
  oldFields = index a
  newFields = index b
  index layout = M.fromList [(declaredPath layout (fieldPath field), fieldSpan field) | field <- activeFields layout]
  noDuplicates = M.size oldFields == length (activeFields a) && M.size newFields == length (activeFields b)
  oldAddresses = addressIndex a
  newAddresses = addressIndex b
  addressIndex = M.fromList . map (\field -> (fieldSpan field, fieldType field)) . addresses
  mismatches = mapMaybe check (M.keys (M.union oldFields newFields))
  check path = case (M.lookup path oldFields, M.lookup path newFields) of
    (Just x, Just y) ->
      let ox = word oldBytes x
          ny = word newBytes y
          comparison = case (M.lookup x oldAddresses, M.lookup y newAddresses) of
            (Nothing, Nothing) -> ox == ny && bytes x == bytes y
            (Just c, Just d) -> c == d && targetEqual ox ny
            _ -> False
          targetEqual p q = case (resolveTyped (imageElf old) (imageOwner old) a x (fromInteger p),
                                  resolveTyped (imageElf new) (imageOwner new) b y (fromInteger q)) of
            (Right Stock, Right Stock) -> p == q
            (Right (Owned ns u), Right (Owned ms v)) -> any (`elem` ms) ns &&
              if symbolName (imageOwner old) `elem` ns && symbolName (imageOwner new) `elem` ms
                then if u == symbolSize (imageOwner old) || v == symbolSize (imageOwner new)
                  then u == symbolSize (imageOwner old) && v == symbolSize (imageOwner new)
                  else not (S.disjoint (targetPaths a u) (targetPaths b v))
                else u == v
            _ -> False
      in if comparison then Nothing else Just $ object
           ["field" .= path, "old_span" .= spanJson x, "new_span" .= spanJson y,
            "old_value" .= ox, "new_value" .= ny, "address" .= M.member x oldAddresses]
    (x, y) -> Just $ object ["field" .= path, "old_span" .= fmap spanJson x, "new_span" .= fmap spanJson y,
      "reason" .= ("field path exists in only one image" :: String)]
  targetPaths layout offset =
    let fields = [(declaredPath layout (fieldPath field), fromIntegral offset - start area)
          | field <- activeFields layout ++ aggregateFields layout, let area = fieldSpan field,
            not (null (fieldPath field)), inside (fromIntegral (start area)) (fromIntegral (bytes area)) offset]
        exact = filter ((== 0) . snd) fields
        depth = maximum (0 : map (length . fst) fields)
    in S.fromList (if null exact then filter ((== depth) . length . fst) fields else exact)
  paddingDirty = dirty (padding b)
  inactiveDirty = dirty (inactive b)
  dirty = runs . filter ((/= 0) . B.index newBytes) . concatMap spanOffsets

resolve :: Elf -> Word32 -> Either String Target
resolve elf address
  | inOwnedRange elf address = case ownedSymbols elf address of
      [] -> Left "word lies in an owned range but names no symbol"
      symbol : aliases
        | all ((== extent symbol) . extent) aliases ->
            Right (Owned (sort (map symbolName (symbol : aliases))) (address - symbolValue symbol))
        | otherwise -> Left ("owned word has overlapping symbol ranges: " ++ show (map symbolName (symbol : aliases)))
  | any stockSymbol (elfSymbols elf) = Right Stock
  | otherwise = Left "word names no stock symbol"
 where
  stockSymbol symbol = symbolSection symbol == Absolute && not (null (symbolName symbol)) && contains address symbol
  extent symbol = (symbolValue symbol, symbolSize symbol, symbolSection symbol)

inOwnedRange :: Elf -> Word32 -> Bool
inOwnedRange elf address = any (\section -> sectionAllocated section &&
  inside (sectionAddress section) (sectionSize section) address) (elfSections elf)

ownedSymbols :: Elf -> Word32 -> [Symbol]
ownedSymbols elf address = nub [s | s <- elfSymbols elf, not (null (symbolName s)), inAllocated elf s,
  symbolKind s `elem` [ObjectSymbol, FunctionSymbol], contains address s]

contains :: Word32 -> Symbol -> Bool
contains address symbol = inside (symbolValue symbol) (max 1 (symbolSize symbol)) address

findIntegers :: String -> Image -> B.ByteString -> Layout -> [Value]
findIntegers role image snapshot = mapMaybe row . integers
 where
  row field = do
    let value = word snapshot (fieldSpan field)
        address = fromInteger value
        elf = imageElf image
    if value > toInteger (maxBound :: Word32) || not (inOwnedRange elf address)
      then Nothing
      else case ownedSymbols elf address of
        [] -> Nothing
        symbols -> Just $ object ["image" .= role, "field" .= fieldPath field, "span" .= spanJson (fieldSpan field),
          "value" .= value, "symbols" .= map symbolName symbols]

word :: B.ByteString -> Span -> Integer
word snapshot span' = sum [toInteger (B.index snapshot (start span' + i)) `shiftL` (8 * i) | i <- [0 .. bytes span' - 1]]

describeLayout :: Layout -> Symbol -> Symbol -> Value
describeLayout layout owner ready = object
  [ "owner_address" .= symbolValue owner, "owner_bytes" .= symbolSize owner
  , "readiness" .= object ["address" .= symbolValue ready, "bytes" .= symbolSize ready, "symbol" .= symbolName ready]
  , "address_classes" .= [object ["class" .= addressClassName kind, "words" .= length (filter ((== kind) . fieldType) (addresses layout))]
    | kind <- [minBound .. maxBound]]
  , "padding" .= map spanJson (padding layout)
  , "inactive" .= map spanJson (inactive layout)
  ]

describeWords :: Elf -> Symbol -> B.ByteString -> Layout -> [Value]
describeWords elf owner snapshot layout =
  [ object ["field" .= fieldPath field, "path" .= declaredPath layout (fieldPath field),
      "offset" .= start (fieldSpan field), "class" .= addressClassName (fieldType field),
      "value" .= value, "target" .= target (resolveTyped elf owner layout (fieldSpan field) value)]
  | field <- addresses layout, let value = fromInteger (word snapshot (fieldSpan field))]
 where
  target (Right (Owned names offset)) = object ["owned" .= names, "offset" .= offset]
  target (Right Stock) = object ["stock" .= True]
  target (Left reason) = object ["unresolved" .= reason]

describeFields :: Layout -> Value
describeFields layout = object
  [ "active" .= map fieldJson (activeFields layout)
  , "inactive" .= map fieldJson (inactiveFields layout)
  , "aggregates" .= map fieldJson (aggregateFields layout)
  ]
 where
  fieldJson field = object ["field" .= fieldPath field, "path" .= declaredPath layout (fieldPath field),
    "span" .= spanJson (fieldSpan field)]

spanJson :: Span -> Value
spanJson span' = object ["offset" .= start span', "bytes" .= bytes span']

sha256 :: B.ByteString -> String
sha256 = concatMap (\byte -> if byte < 16 then '0' : showHex byte "" else showHex byte "") . B.unpack . SHA.hash

one :: String -> [a] -> Either String a
one _ [value] = Right value
one name xs = Left ("expected one " ++ name ++ ", found " ++ show (length xs))
