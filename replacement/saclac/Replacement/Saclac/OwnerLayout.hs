{-# LANGUAGE OverloadedStrings #-}
module Replacement.Saclac.OwnerLayout
  ( AddressClass(..), Span(..), Field(..), Layout(..), LayoutRoot(..)
  , readLayoutDwarf, layoutRoot, snapshotLayout, addressClassName, spanOffsets, runs
  , TypeFact(..), MemberFact(..), VariantFact(..), layoutFacts
  , declaredPath
  ) where

import Control.Exception (evaluate)
import Control.Monad (forM, unless)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy.Char8 as L
import Data.Bits (shiftL, testBit)
import Data.List (intercalate, isPrefixOf, sortOn)
import qualified Data.IntSet as I
import qualified Data.Map.Strict as M
import Data.Maybe (fromMaybe)
import qualified Data.Set as S
import Data.Word (Word64)
import Replacement.Saclac.QualificationLayout (Attr(..), Die(..), DwarfFile(..), DwarfObject(..), parseDwarf)
import System.Exit (ExitCode(..))
import System.Process (CreateProcess(..), StdStream(..), proc, waitForProcess, withCreateProcess)

data AddressClass = Reference | FunctionPointer | RawPointer | StockCallback | Shared
  deriving (Eq, Ord, Show, Enum, Bounded)

data Span = Span { start :: Int, bytes :: Int } deriving (Eq, Ord, Show)
data Field a = Field { fieldSpan :: Span, fieldPath :: [String], fieldType :: a } deriving (Eq, Ord, Show)
data Layout = Layout
  { addresses :: [Field AddressClass]
  , integers :: [Field ()]
  , padding :: [Span]
  , inactive :: [Span]
  , zeroSizedPointees :: S.Set Span
  , activeFields :: [Field ()]
  , inactiveFields :: [Field ()]
  , aggregateFields :: [Field ()]
  , inPlaceCells :: S.Set [String]
  } deriving (Show)

data LayoutRoot = LayoutRoot
  { ownerName :: String
  , ownerSize :: Int
  , readyName :: String
  , readySize :: Int
  , rootObject :: DwarfObject
  , rootType :: Die
  }

data Variants = Selected | AllVariants deriving (Eq)

data Piece = Data (Field ()) | Pointer (Field AddressClass) Bool | IntegerField (Field ()) | Inactive (Field ()) | Aggregate (Field ()) Bool

data MemberFact = MemberFact String Span deriving (Eq, Ord, Show)
data VariantFact = VariantFact String [MemberFact] deriving (Eq, Ord, Show)
data TypeFact = TypeFact String Int [MemberFact] [VariantFact] (Maybe Span) deriving (Eq, Ord, Show)

addressClassName :: AddressClass -> String
addressClassName Reference = "reference"
addressClassName FunctionPointer = "function_pointer"
addressClassName RawPointer = "raw_pointer"
addressClassName StockCallback = "StockCallbackWord"
addressClassName Shared = "SharedAddress"

readLayoutDwarf :: FilePath -> FilePath -> IO (Either String DwarfFile)
readLayoutDwarf tool elf = withCreateProcess (proc tool ["--debug-info", elf]) {std_out = CreatePipe} $
  \_ out _ process -> case out of
    Nothing -> pure (Left "llvm-dwarfdump stdout pipe unavailable")
    Just pipe -> do
      text <- L.hGetContents pipe
      let dwarf = parseDwarf (unlines [L.unpack line | line <- L.lines text, keep line])
      _ <- evaluate (sum [M.size (objectDies unit) | unit <- dwarfObjects dwarf])
      code <- waitForProcess process
      pure $ case code of
        ExitSuccess -> Right dwarf
        ExitFailure n -> Left ("llvm-dwarfdump exited " ++ show n ++ " for " ++ elf)
 where
  keep line = "0x" `L.isPrefixOf` line || case L.takeWhile (`notElem` [' ', '\t']) (L.dropWhile (\c -> c == '\t' || c == ' ') line) of
    token -> token `elem`
      ["DW_AT_name", "DW_AT_type", "DW_AT_linkage_name", "DW_AT_byte_size", "DW_AT_count", "DW_AT_upper_bound",
       "DW_AT_lower_bound", "DW_AT_data_member_location", "DW_AT_discr", "DW_AT_discr_value", "DW_AT_discr_list",
       "DW_AT_encoding", "DW_AT_const_value"]

layoutRoot :: String -> [String] -> DwarfFile -> Either String LayoutRoot
layoutRoot name linked dwarf = do
  (unit, owner, ownerLink) <- one ("linked DWARF variable " ++ name)
    [(unit, die, linkage) | unit <- dwarfObjects dwarf, die <- M.elems (objectDies unit),
      dieTag die == "DW_TAG_variable", nameOf die == Just name,
      let linkage = symbolOf die, linkage `elem` linked]
  (ready, readyLink) <- one "linked DWARF readiness variable"
    [(die, linkage) | die <- M.elems (objectDies unit), dieTag die == "DW_TAG_variable", nameOf die == Just "READY",
      let linkage = symbolOf die, linkage `elem` linked,
      linkage == "READY" || linkage == take (length ownerLink - length name - length (show (length name))) ownerLink ++ "5READY"]
  ownerTy <- typeOf unit owner
  readyTy <- typeOf unit ready
  size <- typeSize unit ownerTy
  readyBytes <- typeSize unit readyTy
  unless (size > 0 && readyBytes > 0) (Left "empty OWNER or readiness type")
  pure (LayoutRoot ownerLink size readyLink readyBytes unit ownerTy)
 where
  symbolOf die = fromMaybe (fromMaybe "" (nameOf die)) (stringAttr "DW_AT_linkage_name" die)

layoutFacts :: LayoutRoot -> Either String [TypeFact]
layoutFacts root = visit S.empty [rootType root]
 where
  unit = rootObject root
  visit _ [] = pure []
  visit visited (die : rest)
    | S.member (dieOffset die) visited = visit visited rest
    | otherwise = do
        (fact, next) <- describe die
        more <- visit (S.insert (dieOffset die) visited) (next ++ rest)
        pure (maybe more (: more) fact)
  describe die = case dieTag die of
    "DW_TAG_structure_type" -> aggregate die
    "DW_TAG_union_type" -> aggregate die
    "DW_TAG_array_type" -> underlying die
    "DW_TAG_typedef" -> underlying die
    "DW_TAG_const_type" -> underlying die
    "DW_TAG_volatile_type" -> underlying die
    "DW_TAG_restrict_type" -> underlying die
    _ -> pure (Nothing, [])
  underlying die = do
    base <- typeOf unit die
    pure (Nothing, [base])
  aggregate die = do
    size <- typeSize unit die
    if size == 0 then pure (Nothing, []) else do
      name <- maybe (Left "unnamed occupied DWARF aggregate") Right (nameOf die)
      (fields, types) <- mapFields 0 die
      case children "DW_TAG_variant_part" die of
        [] | dieTag die == "DW_TAG_union_type" ->
             pure (Just (TypeFact name size [] [VariantFact (takeWhile (/= '<') name) fields] Nothing), types)
           | otherwise -> pure (Just (TypeFact name size fields [] Nothing), types)
        [part] -> do
          let variants = children "DW_TAG_variant" part
          (cases, caseTypes) <- unzip <$> mapM variant variants
          let explicit = all ((/= Nothing) . integerAttr "DW_AT_discr_value") variants
          tag <- case (explicit, refOf "DW_AT_discr" part) of
            (True, Just ref) -> do
              (MemberFact _ area, _) <- deref unit ref >>= memberFact 0
              pure (Just area)
            _ -> pure Nothing
          pure (Just (TypeFact name size fields cases tag), types ++ concat caseTypes)
        _ -> Left ("DWARF type has multiple variant parts: " ++ name)
  variant die = do
    member <- one "DWARF variant payload" (children "DW_TAG_member" die)
    (MemberFact name area, layout) <- memberFact 0 member
    (fields, types) <- mapFields (start area) layout
    pure (VariantFact name fields, types)
  mapFields base die = unzip <$> mapM (memberFact base) (children "DW_TAG_member" die)
  memberFact base member = do
    typ <- typeOf unit member
    width <- typeSize unit typ
    offset <- intAttr "DW_AT_data_member_location" member
    pure (MemberFact (fromMaybe "" (nameOf member)) (Span (base + offset) width), typ)

snapshotLayout :: LayoutRoot -> B.ByteString -> Either String Layout
snapshotLayout root image = do
  unless (B.length image == ownerSize root) (Left "snapshot size differs from OWNER type")
  fields <- walk Selected [] 0 (rootType root)
  gaps <- complement (Span 0 (ownerSize root)) (map pieceSpan (filter isActive fields))
  let inactiveMembers = [field | Inactive field <- fields]
      inactiveBytes = I.fromList (concatMap (spanOffsets . fieldSpan) inactiveMembers)
      unused = concatMap spanOffsets gaps
  pure (Layout
    (sortOn fieldSpan [field | Pointer field _ <- fields])
    (sortOn fieldSpan [field | IntegerField field <- fields])
    (runs [i | i <- unused, I.notMember i inactiveBytes])
    (runs [i | i <- unused, I.member i inactiveBytes])
    (S.fromList [fieldSpan field | Pointer field True <- fields])
    (sortOn fieldSpan (map pieceField (filter isActive fields)))
    inactiveMembers
    [field | Aggregate field _ <- fields]
    (S.fromList [fieldPath field | Aggregate field True <- fields]))
 where
  unit = rootObject root
  walk mode path offset die = do
    width <- typeSize unit die
    let area = Span offset width
        field = Field area (reverse path)
        scalar = [Data (field ()) | width > 0]
        descend = walk mode path offset
    case addressClass unit die of
      Just kind -> do
        unless (width == 4) (bad path "address field does not occupy one ARM word")
        let zeroSized = case typeOf unit die >>= typeSize unit of
              Right 0 -> True
              _ -> False
        pure [Pointer (field kind) zeroSized]
      Nothing | width == 0 -> pure []
      Nothing -> case dieTag die of
        "DW_TAG_base_type" -> pure $ if integerType die
          then [IntegerField (field ())] else scalar
        "DW_TAG_enumeration_type" -> do
          whenSelected mode $ do
            ty <- typeOf unit die
            let value = discriminantOf ty area
                values = map (integerAttr "DW_AT_const_value") (children "DW_TAG_enumerator" die)
            unless (Just value `elem` values) (bad path ("unrecognized enum value " ++ show value))
          pure scalar
        "DW_TAG_typedef" -> typeOf unit die >>= descend
        "DW_TAG_const_type" -> typeOf unit die >>= descend
        "DW_TAG_volatile_type" -> typeOf unit die >>= descend
        "DW_TAG_restrict_type" -> typeOf unit die >>= descend
        "DW_TAG_structure_type" -> do
          ordinary <- concat <$> mapM (memberFields mode path area) (children "DW_TAG_member" die)
          parts <- concat <$> mapM (variantFields mode path area) (children "DW_TAG_variant_part" die)
          pure (Aggregate (field ()) ("InPlaceCell<" `isPrefixOf` fromMaybe "" (nameOf die)) : ordinary ++ parts)
        "DW_TAG_union_type" | "MaybeUninit<" `isPrefixOf` fromMaybe "" (nameOf die) -> do
          active <- one "MaybeUninit value" (filter ((== Just "value") . nameOf) (children "DW_TAG_member" die))
          memberFields mode path area active
        "DW_TAG_array_type" -> do
          cell <- typeOf unit die
          stride <- typeSize unit cell
          unless (stride > 0 && width `mod` stride == 0) (bad path "array shape differs from element size")
          members <- concat <$> forM [0 .. width `div` stride - 1] (\i -> walk mode (("[" ++ show i ++ "]") : path) (offset + i * stride) cell)
          pure (Aggregate (field ()) False : members)
        tag -> bad path ("unsupported occupied layout tag " ++ tag ++ " " ++ show (nameOf die))
  memberFields mode path area member = do
    offset <- intAttr "DW_AT_data_member_location" member
    typ <- typeOf unit member
    width <- typeSize unit typ
    unless (offset <= bytes area && width <= bytes area - offset) (bad path "field extends outside its type")
    walk mode (fromMaybe "<anonymous>" (nameOf member) : path) (start area + offset) typ
  variantFields mode path area part = do
    let variants = children "DW_TAG_variant" part
        members = children "DW_TAG_member"
        fieldsFor how = fmap concat . mapM (memberFields how path area)
    unless (all (M.notMember "DW_AT_discr_list" . dieAttrs) variants)
      (bad path "DWARF discriminant lists are unsupported")
    case (mode, refOf "DW_AT_discr" part) of
      (AllVariants, tagRef) -> do
        tag <- traverse (deref unit) tagRef
        fieldsFor AllVariants (maybe [] pure tag ++ concatMap members variants)
      (Selected, Nothing) -> do
        active <- one "discriminant-less DWARF variant" variants
        fieldsFor Selected (members active)
      (Selected, Just ref) -> do
        tag <- deref unit ref
        offset <- intAttr "DW_AT_data_member_location" tag
        ty <- typeOf unit tag
        width <- typeSize unit ty
        unless (width > 0 && width <= 8 && offset <= bytes area && width <= bytes area - offset)
          (bad path "discriminant extends outside its type")
        let value = discriminantOf ty (Span (start area + offset) width)
            matches = filter ((== Just value) . integerAttr "DW_AT_discr_value") variants
        active <- one ("variant for discriminant " ++ show value ++ " at " ++ intercalate "." (reverse path)) $
          if null matches then filter ((== Nothing) . integerAttr "DW_AT_discr_value") variants else matches
        body <- fieldsFor Selected (members active)
        alternatives <- fieldsFor AllVariants (concatMap members (filter ((/= dieOffset active) . dieOffset) variants))
        let tagSpan = Span (start area + offset) width
        -- A niche discriminant can overlap an occupied field in the selected variant.
        discriminant <- if any (overlaps tagSpan . pieceSpan) (filter isActive body)
          then pure [] else fieldsFor Selected [tag]
        pure (discriminant ++ body ++ map (Inactive . pieceField) (filter isActive alternatives))
  wordFrom offset width = sum [toInteger (B.index image (offset + i)) `shiftL` (8 * i) | i <- [0 .. width - 1]]
  discriminantOf ty area =
    let width = bytes area
        raw = wordFrom (start area) width
        signed = encoding ty `elem` [Just "DW_ATE_signed", Just "DW_ATE_signed_char"]
    in if signed && testBit raw (8 * width - 1) then raw - (1 `shiftL` (8 * width)) else raw
  whenSelected Selected action = action
  whenSelected AllVariants _ = pure ()
  bad path detail = Left (intercalate "." (reverse path) ++ ": " ++ detail)

pieceSpan :: Piece -> Span
pieceSpan = fieldSpan . pieceField

pieceField :: Piece -> Field ()
pieceField (Data field) = field
pieceField (Pointer field _) = Field (fieldSpan field) (fieldPath field) ()
pieceField (IntegerField field) = field
pieceField (Inactive field) = field
pieceField (Aggregate field _) = field

isActive :: Piece -> Bool
isActive (Inactive _) = False
isActive (Aggregate _ _) = False
isActive _ = True

declaredPath :: Layout -> [String] -> [String]
declaredPath layout = go []
 where
  go prefix ("borrow" : "borrow" : rest) | S.member prefix (inPlaceCells layout) = prefix ++ ("borrow" : rest)
  go prefix (member : rest) = go (prefix ++ [member]) rest
  go prefix [] = prefix

spanOffsets :: Span -> [Int]
spanOffsets span' = [start span' .. start span' + bytes span' - 1]

runs :: [Int] -> [Span]
runs [] = []
runs (first : rest) = go first first rest
 where
  go begin end (next : more) | next == end + 1 = go begin next more
  go begin end more = Span begin (end - begin + 1) : runs more

complement :: Span -> [Span] -> Either String [Span]
complement area = go (start area) . sortOn start
 where
  end = start area + bytes area
  go pos [] = pure [Span pos (end - pos) | pos < end]
  go pos (item : rest) = do
    unless (start item >= pos && bytes item <= end - start item) (Left ("overlapping or out-of-bounds DWARF field " ++ show item))
    more <- go (start item + bytes item) rest
    pure ([Span pos (start item - pos) | start item > pos] ++ more)

overlaps :: Span -> Span -> Bool
overlaps a b = start a < start b + bytes b && start b < start a + bytes a

addressClass :: DwarfObject -> Die -> Maybe AddressClass
addressClass unit die = case nameOf die of
  Just "StockCallbackWord" -> Just StockCallback
  Just "SharedAddress" -> Just Shared
  _ -> case dieTag die of
    "DW_TAG_reference_type" -> Just Reference
    "DW_TAG_rvalue_reference_type" -> Just Reference
    "DW_TAG_pointer_type"
      | maybe False ("&" `isPrefixOf`) (nameOf die) -> Just Reference
      | Right pointee <- typeOf unit die, dieTag pointee == "DW_TAG_subroutine_type" -> Just FunctionPointer
      | otherwise -> Just RawPointer
    _ -> Nothing

typeSize :: DwarfObject -> Die -> Either String Int
typeSize unit die = case integerAttr "DW_AT_byte_size" die of
  Just _ -> intAttr "DW_AT_byte_size" die
  Nothing -> case dieTag die of
    "DW_TAG_pointer_type" -> pure 4
    "DW_TAG_reference_type" -> pure 4
    "DW_TAG_rvalue_reference_type" -> pure 4
    "DW_TAG_typedef" -> underlying
    "DW_TAG_const_type" -> underlying
    "DW_TAG_volatile_type" -> underlying
    "DW_TAG_restrict_type" -> underlying
    "DW_TAG_array_type" -> do
      element <- underlying
      bounds <- mapM count (children "DW_TAG_subrange_type" die)
      unless (not (null bounds)) (Left "array without DWARF bounds")
      hostInt "array byte size" (product (toInteger element : bounds))
    tag -> Left ("missing DWARF byte size in " ++ tag ++ " " ++ show (nameOf die) ++ " at " ++ show (dieOffset die))
 where
  underlying = typeOf unit die >>= typeSize unit
  count bound = case integerAttr "DW_AT_count" bound of
    Just n | n >= 0 -> pure n
    _ | Just upper <- integerAttr "DW_AT_upper_bound" bound ->
          let lower = fromMaybe 0 (integerAttr "DW_AT_lower_bound" bound)
          in if upper >= lower then pure (upper - lower + 1) else Left "inverted DWARF array bounds"
      | otherwise -> Left "missing DWARF array bounds"

children :: String -> Die -> [Die]
children tag = filter ((== tag) . dieTag) . dieChildren

nameOf :: Die -> Maybe String
nameOf = stringAttr "DW_AT_name"

stringAttr :: String -> Die -> Maybe String
stringAttr name die = M.lookup name (dieAttrs die) >>= attrString

integerAttr :: String -> Die -> Maybe Integer
integerAttr name die = M.lookup name (dieAttrs die) >>= attrInt

refOf :: String -> Die -> Maybe Word64
refOf name die = M.lookup name (dieAttrs die) >>= attrRef

encoding :: Die -> Maybe String
encoding die = attrText <$> M.lookup "DW_AT_encoding" (dieAttrs die)

integerType :: Die -> Bool
integerType die = encoding die `elem` map Just ["DW_ATE_signed", "DW_ATE_unsigned", "DW_ATE_signed_char", "DW_ATE_unsigned_char"]

intAttr :: String -> Die -> Either String Int
intAttr name die = maybe (Left ("missing " ++ name ++ " for " ++ show (nameOf die))) (hostInt name) (integerAttr name die)

hostInt :: String -> Integer -> Either String Int
hostInt name value
  | value >= 0 && value <= toInteger (maxBound :: Int) = Right (fromInteger value)
  | otherwise = Left ("invalid " ++ name ++ ": " ++ show value)

typeOf :: DwarfObject -> Die -> Either String Die
typeOf unit die = maybe (Left ("missing DWARF type for " ++ show (nameOf die))) (deref unit) (refOf "DW_AT_type" die)

deref :: DwarfObject -> Word64 -> Either String Die
deref unit ref = maybe (Left ("unresolved DWARF reference " ++ show ref)) Right (M.lookup ref (objectDies unit))

one :: String -> [a] -> Either String a
one _ [value] = Right value
one name xs = Left ("expected one " ++ name ++ ", found " ++ show (length xs))
