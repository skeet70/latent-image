{-# LANGUAGE OverloadedStrings #-}
module ShimCatalog where

import qualified ArmElf as E
import qualified BuildInventory as I
import Control.Monad (forM, unless, when)
import Data.Aeson
import qualified Data.Aeson.KeyMap as KM
import Data.Aeson.Types (Parser)
import qualified Data.ByteString as B
import Data.Char (isAlphaNum, isHexDigit)
import Data.List (intercalate, isPrefixOf, sortOn)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Text (Text, unpack)
import Data.Word (Word32)
import qualified Emulation.Sha256 as SHA
import qualified FujiAF.Host as H
import qualified LinkedReferences
import StockEntries (StockEntries (..), Entry (..), codeIndex, hexValue, inCode)
import System.Directory (doesFileExist, listDirectory)
import System.FilePath ((</>), isAbsolute, splitDirectories)

newtype UnitId = UnitId String deriving (Eq, Ord, Show)
newtype ImageId = ImageId String deriving (Eq, Ord, Show)
newtype ShimId = ShimId String deriving (Eq, Ord, Show)
newtype SymbolName = SymbolName String deriving (Eq, Ord, Show)
newtype Digest = Digest String deriving (Eq, Ord, Show)
newtype ContractPath = ContractPath FilePath deriving (Eq, Ord, Show)
newtype GuestAddress = GuestAddress Word32 deriving (Eq, Ord, Show)
data Truth = Established | Refuted | Unestablished deriving (Eq, Show)
data ShimState = Required | ConditionMet | Removed deriving (Eq, Show)
data Ownership = NotOwned | PartlyOwned | Owned deriving (Eq, Show)
data UnitClass = LinkedUnit | ReferenceUnit | ModuleUnit deriving (Eq, Show)
data ImageClass = Production | ReferenceImage | Qualification deriving (Eq, Show)
data Kind = StockExport | Veneer | RetainedImport | CallbackRegistry | KernelSlot | LayoutView | AssemblySeam | OwnedBridge deriving (Eq, Show, Enum, Bounded)
data EvidenceKind = Export | Import | Layout | Publication | RetainedEntry | Reference deriving (Eq, Show)
data Predicates = Predicates { callerClosure :: Truth, sameImageComparison :: Truth, directOwnedApi :: Truth } deriving (Eq, Show)
data ComparisonReceipt = ComparisonReceipt ContractPath Digest Digest deriving (Eq, Show)
data ComparisonProof = ComparisonProof ImageId Digest [UnitId] Predicates Bool deriving (Eq, Show)
data Evidence = Evidence { evidenceImage :: Maybe ImageId, evidenceKind :: EvidenceKind, evidenceSymbols :: [SymbolName], evidenceAddresses :: [GuestAddress], evidenceTargets :: [GuestAddress], evidenceContract :: Maybe ContractPath, evidenceRequirement :: String, evidenceDispatchers :: [LinkedReferences.Dispatcher], evidenceSiteExceptions :: [LinkedReferences.SiteException], evidenceCodeExceptions :: [CodeException] } deriving (Eq, Show)
-- | The closed kinds of stock code address an image may reference without it being a function entry:
-- the word after a guard's site (GuardContinuation address site), a patched site with its stock word
-- (PatchSite address word), and a code word read as data (CodeAsData address).
data CodeException = GuardContinuation Word32 Word32 | PatchSite Word32 Word32 | CodeAsData Word32 deriving (Eq, Show)
data Row = Row { rowId :: ShimId, rowShim :: String, rowKind :: Kind, rowOther :: String, rowOwned :: Ownership, rowRemoval :: String, rowState :: ShimState, rowEvidence :: [Evidence], rowPredicates :: Predicates, rowComparison :: Maybe ComparisonReceipt, rowConsumers :: [UnitId] } deriving (Eq, Show)
data Unit = Unit { unitId :: UnitId, unitSummary :: String, unitClass :: UnitClass, unitRows :: [Row] } deriving (Eq, Show)
data PinnedArtifact = PinnedArtifact ContractPath Digest deriving (Eq, Show)
-- | A linked image; `imageVariantOf` names the image it is a variant of, whose stock targets the gate output
-- compares with its own; `imageRangeEnforced` (`"range_rule": "enforced"`) makes the range rule refuse it rather
-- than report what it finds.
data Image = Image { imageId :: ImageId, imageElf :: ContractPath, imageUnits :: [UnitId], imageClass :: ImageClass, imageContracts :: [ContractPath], imageExports :: [SymbolName], imageImports :: [SymbolName], imageExpected :: Maybe Digest, imageQualified :: [PinnedArtifact], imageVariantOf :: Maybe ImageId, imageRangeEnforced :: Bool } deriving (Eq, Show)
data ReferenceArtifact = ReferenceArtifact ImageId [UnitId] ContractPath String deriving (Eq, Show)
data Manifest = Manifest [Image] [ReferenceArtifact] deriving (Eq, Show)
data ErrorCode = MissingDeclaration | MissingExport | UnexpectedImport | StaleArtifact | FalseRemoval | ContradictorySeam | UnboundSeam | InvalidCatalog | MissingArtifact | UnverifiedStockEntry deriving (Eq, Show)
data Refusal = Refusal ErrorCode String deriving (Eq, Show)
data RowOutcome = RowOutcome ShimId Truth ShimState deriving (Eq, Show)
-- | An admitted image: its rows' outcomes; the stock addresses it references (outside its own sections) and, of
-- those, the ones its rows declare as code exceptions or published labels; the image it is a variant of; the
-- declared dispatchers whose argument word count is untraced, then each resolved call whose count is unknown;
-- whether the range rule is enforced on it, with what the rule finds (empty when enforced); every stock code
-- address the rule judges, with how the image reaches it; the sites whose targets the gate does not judge (opaque
-- transfers, and dispatcher calls a site exception takes without a target set); and each target set's base sites
-- and members.
data ImageOutcome = ImageOutcome { outcomeImage :: ImageId, outcomeDigest :: Digest, outcomeRows :: [RowOutcome], outcomeTargets :: S.Set Word32, outcomeExcepted :: S.Set Word32, outcomeVariantOf :: Maybe ImageId, outcomeUntraced :: [String], outcomeRangeEnforced :: Bool, outcomeRangeUnverified :: [Word32], outcomeRangeJudged :: M.Map Word32 Reach, outcomeUnjudged :: S.Set Word32, outcomeTargetSets :: [(S.Set Word32,S.Set Word32)] } deriving (Eq, Show)
-- | How an image reaches a stock code address the range rule judges: a row declares it as a target; otherwise a
-- call through a declared dispatcher resolves to it (its argument words checked where traced), a transfer the image
-- makes reaches it (a branch, a branch relocation or a walked transfer: no argument check), or the image only holds
-- it as a word (a data reference no resolved call reaches).
data Reach = DeclaredTarget | Dispatched | Transferred | Held deriving (Eq, Ord, Show)

nonempty :: String -> Text -> Parser String
nonempty label value = let text = unpack value in if null text then fail (label ++ " cannot be empty") else pure text
identifier :: String -> Text -> Parser String
identifier label value = do
  text <- nonempty label value
  unless (all (\c -> isAlphaNum c || c `elem` ("_-./:+" :: String)) text) (fail (label ++ " contains unsupported characters"))
  pure text
instance FromJSON UnitId where parseJSON = withText "unit id" (fmap UnitId . identifier "unit id")
instance FromJSON ImageId where
  parseJSON = withText "image id" $ \v -> do
    text <- identifier "image id" v
    unless ("//" `isPrefixOf` text && ':' `elem` text) (fail "Bazel image label required")
    pure (ImageId text)
instance FromJSON ShimId where parseJSON = withText "shim id" (fmap ShimId . identifier "shim id")
instance FromJSON SymbolName where parseJSON = withText "symbol" (fmap SymbolName . nonempty "symbol")
instance FromJSON GuestAddress where parseJSON value = GuestAddress <$> parseJSON value
instance FromJSON Digest where
  parseJSON = withText "sha256" $ \v -> do
    let text = unpack v
    unless (length text == 64 && all isHexDigit text) (fail "SHA256 required")
    pure (Digest text)
instance FromJSON ContractPath where
  parseJSON = withText "contract path" $ \v -> do
    text <- nonempty "contract path" v
    unless (not (isAbsolute text) && all (`notElem` ["..", "."]) (splitDirectories text)) (fail "repository-relative path required")
    pure (ContractPath text)
closed :: String -> [(Text,a)] -> Value -> Parser a
closed name entries = withText name $ \text -> maybe (fail ("unknown " ++ name)) pure (lookup text entries)
instance FromJSON Truth where parseJSON = closed "predicate" [("true",Established),("false",Refuted),("unestablished",Unestablished)]
instance FromJSON ShimState where parseJSON = closed "shim state" [("required",Required),("condition met",ConditionMet),("removed",Removed)]
instance FromJSON Ownership where parseJSON = closed "ownership" [("no",NotOwned),("partly",PartlyOwned),("yes",Owned)]
instance FromJSON UnitClass where parseJSON = closed "unit classification" [("linked",LinkedUnit),("reference-only",ReferenceUnit),("module",ModuleUnit)]
instance FromJSON ImageClass where parseJSON = closed "image classification" [("production",Production),("reference-only",ReferenceImage),("qualification",Qualification)]
kindName :: Kind -> String
kindName kind = case kind of
  StockExport -> "stock-ABI export"
  Veneer -> "veneer or carrier at a stock address"
  RetainedImport -> "trampoline into retained stock"
  CallbackRegistry -> "callback registry for guest words"
  KernelSlot -> "kernel interface slot"
  LayoutView -> "guest-memory layout view"
  AssemblySeam -> "retained stock seam in assembly"
  OwnedBridge -> "C-ABI bridge between two owned units"
instance FromJSON Kind where parseJSON = withText "shim kind" $ \text -> maybe (fail "unknown shim kind") pure (lookup (unpack text) [(kindName kind,kind) | kind <- [minBound .. maxBound]])
instance FromJSON EvidenceKind where parseJSON = closed "evidence kind" [("export",Export),("retained-import",Import),("layout",Layout),("publication",Publication),("retained-entry",RetainedEntry),("reference-only",Reference)]
instance FromJSON Predicates where parseJSON = withObject "predicates" $ \o -> Predicates <$> o .: "caller_closure" <*> o .: "same_image_comparison" <*> o .: "direct_owned_api"
instance FromJSON ComparisonReceipt where parseJSON = withObject "comparison receipt" $ \o -> ComparisonReceipt <$> o .: "path" <*> o .: "sha256" <*> o .: "image_sha256"
instance FromJSON ComparisonProof where
  parseJSON = withObject "same-image comparison proof" $ \o -> do
    version <- o .: "schema" :: Parser Int
    unless (version == 1) (fail "unsupported comparison proof")
    ComparisonProof <$> o .: "image" <*> o .: "image_sha256" <*> o .: "compared_units" <*> o .: "predicates" <*> o .: "accepted"
instance FromJSON Evidence where parseJSON = withObject "evidence" $ \o -> Evidence <$> o .:? "image" <*> o .: "kind" <*> o .:? "symbols" .!= [] <*> o .:? "addresses" .!= [] <*> o .:? "retained_targets" .!= [] <*> o .:? "contract" <*> o .: "requirement" <*> (mapM dispatcher =<< o .:? "dispatchers" .!= []) <*> (mapM siteException =<< o .:? "site_exceptions" .!= []) <*> (mapM codeException =<< o .:? "code_exceptions" .!= [])

-- | `{"site", "word", "reading"}`: a dispatcher call the rules refuse or an opaque indirect transfer, bound to its
-- instruction word; an owned-target site may add `"table"`, the in-image words its target is loaded from, and a
-- constant-target call or an opaque transfer `"targets"`, its target set: every constant the walk sees there, each a
-- verified stock entry, then the site's targets. A target set may add `"base_sites"`, the base image's sites of the
-- same call whose targets the gate does not judge, for the variant line.
siteException :: Value -> Parser LinkedReferences.SiteException
siteException = withObject "site exception" $ \o -> LinkedReferences.SiteException <$> (o .: "site" >>= hexValue) <*> (o .: "word" >>= hexValue) <*> (o .: "reading" >>= nonempty "site exception reading") <*> (mapM hexValue =<< o .:? "table" .!= []) <*> (mapM hexValue =<< o .:? "targets" .!= []) <*> (mapM hexValue =<< o .:? "base_sites" .!= [])

codeException :: Value -> Parser CodeException
codeException = withObject "code exception" $ \o -> do
  kind <- o .: "kind" :: Parser Text
  case kind of
    "guard-continuation" -> GuardContinuation <$> (o .: "address" >>= hexValue) <*> (o .: "site" >>= hexValue)
    "patch-site" -> PatchSite <$> (o .: "address" >>= hexValue) <*> (o .: "old_word" >>= hexValue)
    "code-as-data" -> CodeAsData <$> (o .: "address" >>= hexValue)
    _ -> fail "code exception kind must be guard-continuation, patch-site or code-as-data"

exceptionAddress :: CodeException -> Word32
exceptionAddress (GuardContinuation address _) = address
exceptionAddress (PatchSite address _) = address
exceptionAddress (CodeAsData address) = address

-- | A dispatcher declaration `{"symbol", "register", "class"}`, the class one of `constant-target`,
-- `owned-target`, `kernel-slot` (with `"content_check"`: where the owed slot content check is
-- recorded) or `stock-callback` (with `"provenance"`: each `{"caller", "register", "path"}`, the word
-- the caller loads through the path of offsets from the stock structure it receives in that
-- register, `{"entry", "register"}`, an exported entry's parameter, `{"table", "levels"}`, a word of
-- the stock table at that address loaded at run-time indices through that many levels, or
-- `{"null": true}`, the constant 0 of a call without a callback). `"words"` declares the argument
-- words it passes its target: `{"register": n}`, the count rn holds at each call, or `{"fixed": n}`.
dispatcher :: Value -> Parser LinkedReferences.Dispatcher
dispatcher = withObject "dispatcher" $ \o -> do
  symbol <- o .: "symbol" >>= nonempty "dispatcher symbol"
  register <- o .: "register"
  unless (register >= 0 && register <= 3) (fail "dispatcher target register must be r0-r3")
  kind <- o .: "class" :: Parser Text
  declared <- o .:? "words"
  count <- traverse argumentWords declared
  (\class' -> LinkedReferences.Dispatcher symbol register class' count) <$> case kind of
    "constant-target" -> pure LinkedReferences.ConstantTarget
    "owned-target" -> pure LinkedReferences.OwnedTarget
    "kernel-slot" -> LinkedReferences.KernelSlot <$> (o .: "content_check" >>= nonempty "kernel-slot content check")
    "stock-callback" -> LinkedReferences.CallbackTarget <$> (mapM provenance =<< o .: "provenance")
    _ -> fail "dispatcher class must be constant-target, owned-target, kernel-slot or stock-callback"
  where
    argumentWords = withObject "argument words" $ \w -> case (KM.size w,KM.member "register" w,KM.member "fixed" w) of
      (1,True,_) -> do
        register <- w .: "register"
        unless (register >= 0 && register <= 3) (fail "word count register must be r0-r3")
        pure (LinkedReferences.WordsIn register)
      (1,_,True) -> do
        count <- w .: "fixed"
        unless (count >= 0) (fail "a fixed word count cannot be negative")
        pure (LinkedReferences.FixedWords count)
      _ -> fail "argument words are {\"register\": n} or {\"fixed\": n}"
    provenance = withObject "callback provenance" $ \p -> do
      null' <- p .:? "null" .!= False
      entry <- p .:? "entry"
      table <- p .:? "table"
      case table of
        Just address -> do
          unless (KM.size p == 2) (fail "a stock-table provenance names only its table and levels")
          levels <- p .: "levels"
          unless (levels >= 1) (fail "a stock-table provenance loads through at least one level")
          LinkedReferences.StockTable <$> hexValue address <*> pure levels
        Nothing -> callerProvenance p null' entry
    callerProvenance p null' entry =
      if null'
        then do
          unless (KM.size p == 1) (fail "a null provenance names nothing else")
          pure LinkedReferences.NullCallback
        else do
          register <- p .: "register"
          unless (register >= 0 && register <= 3) (fail "provenance register must be r0-r3")
          case entry of
            Just name -> do
              unless (KM.size p == 2) (fail "a parameter provenance names only its entry and register")
              LinkedReferences.ParameterOf <$> nonempty "provenance entry" name <*> pure register
            Nothing -> do
              path <- p .: "path"
              when (null path) (fail "a field provenance needs a path")
              LinkedReferences.FieldOf <$> (p .: "caller" >>= nonempty "provenance caller") <*> pure register <*> pure path
instance FromJSON Row where parseJSON = withObject "shim" $ \o -> Row <$> o .: "id" <*> o .: "shim" <*> o .: "kind" <*> o .: "other_side" <*> o .: "owned" <*> o .: "removal" <*> o .: "state" <*> o .: "evidence" <*> o .: "predicates" <*> o .:? "comparison_receipt" <*> o .:? "consumers" .!= []
instance FromJSON Unit where parseJSON = withObject "unit" $ \o -> Unit <$> o .: "unit" <*> o .: "summary" <*> o .: "classification" <*> o .: "rows"
instance FromJSON PinnedArtifact where parseJSON = withObject "qualified artifact" $ \o -> PinnedArtifact <$> o .: "path" <*> o .: "sha256"
instance FromJSON Image where
  parseJSON = withObject "image" $ \o -> Image <$> o .: "id" <*> o .: "elf" <*> o .: "units" <*> o .: "classification" <*> o .:? "contracts" .!= [] <*> o .:? "required_exports" .!= [] <*> o .:? "allowed_imports" .!= [] <*> o .:? "expected_sha256" <*> o .:? "qualified_artifacts" .!= [] <*> o .:? "variant_of" <*> (enforcement =<< o .:? "range_rule")
    where
      enforcement rule = case rule :: Maybe Text of
        Nothing -> pure False
        Just "enforced" -> pure True
        Just _ -> fail "range_rule is \"enforced\" or absent"
instance FromJSON ReferenceArtifact where parseJSON = withObject "reference artifact" $ \o -> ReferenceArtifact <$> o .: "id" <*> o .: "units" <*> o .: "contract" <*> o .: "reason"
instance FromJSON Manifest where
  parseJSON = withObject "image manifest" $ \o -> do
    version <- o .: "version" :: Parser Int
    unless (version == 1) (fail "unsupported shim manifest version")
    Manifest <$> o .: "images" <*> o .:? "references" .!= []

truthName :: Truth -> String
truthName Established = "true"
truthName Refuted = "false"
truthName Unestablished = "unestablished"
stateName :: ShimState -> String
stateName Required = "required"
stateName ConditionMet = "condition met"
stateName Removed = "removed"
removalTruth :: Predicates -> Truth
removalTruth (Predicates caller compared direct)
  | Refuted `elem` [caller,compared,direct] = Refuted
  | all (== Established) [caller,compared,direct] = Established
  | otherwise = Unestablished

readJson :: FromJSON a => FilePath -> IO a
readJson path = readInput (16*1024*1024) path >>= either (H.failH . ((path ++ ": ") ++)) pure . eitherDecodeStrict'
readInput :: Int -> FilePath -> IO B.ByteString
readInput = H.readRegularWith (pure ()) False
loadUnits :: FilePath -> IO [Unit]
loadUnits root = do
  names <- listDirectory (root </> "replacement")
  fmap concat $ forM (sortOn id names) $ \name -> do
    let path = root </> "replacement" </> name </> "shims.json"
    exists <- doesFileExist path
    if exists then do
      unit <- readJson path
      H.ensure (unitId unit == UnitId name) "unit declaration location differs"
      pure [unit]
    else pure []

validateCatalog :: [Unit] -> Manifest -> Either Refusal ()
validateCatalog units (Manifest images references) = do
  unique "unit" (map unitId units)
  unique "image" (map imageId images)
  unique "shim" (map rowId rows)
  unique "linked image path" (map imageElf images)
  forM_ images $ \image -> do
    unique "image unit" (imageUnits image)
    forM_ (imageUnits image) $ \owner -> require (owner `elem` map unitId units) MissingDeclaration (show (imageId image,owner))
    forM_ [base | Just base <- [imageVariantOf image]] $ \base -> require (base /= imageId image && base `elem` map imageId images) MissingDeclaration (show (imageId image,"variant of" :: String,base))
    -- A variant of an image the range rule is enforced on is enforced on too.
    forM_ [base | Just base <- [imageVariantOf image], any (\i -> imageId i == base && imageRangeEnforced i) images] $ \base -> require (imageRangeEnforced image) InvalidCatalog (show (imageId image,"variant of an enforced image" :: String,base))
  forM_ references $ \(ReferenceArtifact target owners _ reason) -> do
    require (not (null reason)) InvalidCatalog (show target)
    require (target `notElem` map imageId images) ContradictorySeam (show target)
    forM_ owners $ \owner -> require (owner `elem` map unitId units) MissingDeclaration (show (target,owner))
  forM_ units $ \unit -> do
    when (unitClass unit == LinkedUnit) $ require (any (elem (unitId unit) . imageUnits) images) MissingDeclaration (show (unitId unit))
    forM_ (unitRows unit) $ \row -> do
      forM_ (rowConsumers row) $ \consumer -> require (consumer `elem` map unitId units) MissingDeclaration (show (rowId row,consumer))
      require (not (null (rowEvidence row))) UnboundSeam (show (rowId row))
      require (not (null (rowRemoval row))) InvalidCatalog (show (rowId row))
      let removal = removalTruth (rowPredicates row)
      when (rowState row /= Required) $ require (removal == Established) FalseRemoval (show (rowId row))
      require (rowState row /= ConditionMet && (removal /= Established || rowState row == Removed)) FalseRemoval (show (rowId row))
      when (sameImageComparison (rowPredicates row) == Established) $ require (rowComparison row /= Nothing) FalseRemoval (show (rowId row))
      forM_ (rowEvidence row) $ \evidence -> do
        require (not (null (evidenceRequirement evidence))) UnboundSeam (show (rowId row))
        case evidenceKind evidence of
          Reference -> do
            require (evidenceImage evidence == Nothing && evidenceContract evidence /= Nothing) ContradictorySeam (show (rowId row))
            require (rowState row == Required) FalseRemoval (show (rowId row))
          _ -> do
            target <- maybe (Left (Refusal UnboundSeam (show (rowId row)))) Right (evidenceImage evidence)
            image <- maybe (Left (Refusal MissingDeclaration (show target))) Right (lookup target [(imageId i,i) | i <- images])
            require (unitId unit `elem` imageUnits image) ContradictorySeam (show (rowId row,target))
            if evidenceKind evidence `elem` [Export,Import]
              then require (not (null (evidenceSymbols evidence))) UnboundSeam (show (rowId row))
              else require (evidenceContract evidence /= Nothing && (not (null (evidenceSymbols evidence)) || not (null (evidenceAddresses evidence)) || not (null (evidenceTargets evidence)))) UnboundSeam (show (rowId row))
  where
    rows = concatMap unitRows units
    unique label values = require (length values == S.size (S.fromList values)) InvalidCatalog ("duplicate " ++ label)
    forM_ = flip mapM_

require :: Bool -> ErrorCode -> String -> Either Refusal ()
require yes code detail = unless yes (Left (Refusal code detail))

-- | `ownedEntry` holds for an address that is the start of a global function of another image of the manifest.
checkImage :: StockEntries -> (Word32 -> Bool) -> [Unit] -> Image -> Digest -> E.Elf -> Either Refusal ImageOutcome
checkImage stock ownedEntry units image digest elf = do
  case imageExpected image of
    Just expected -> require (expected == digest) StaleArtifact (show (imageId image))
    Nothing -> Left (Refusal StaleArtifact ("missing expected identity: " ++ show (imageId image)))
  linked <- referenceTargets (concatMap (evidenceDispatchers . snd) active) siteExceptions elf
  let linkedReferences = S.map GuestAddress (LinkedReferences.linkedTargets linked)
      constantTargets = S.map GuestAddress (LinkedReferences.linkedConstantTargets linked)
      dispatch = LinkedReferences.linkedDispatch linked
  forM_ (imageExports image) $ \name -> require (exported name) MissingExport (show (imageId image,name))
  forM_ actualImports $ \name -> do
    require (name `elem` imageImports image) UnexpectedImport (show (imageId image,name))
    require (any (elem name . evidenceSymbols . snd) active) MissingDeclaration (show (imageId image,name))
  forM_ active $ \(row,evidence) -> do
    let absent = rowState row == Removed
    when absent $ forM_ (rowConsumers row) $ \consumer -> require (consumer `elem` imageUnits image) FalseRemoval (show (rowId row,consumer))
    forM_ (evidenceSymbols evidence) $ \name -> do
      let present = case evidenceKind evidence of
            Export -> exported name
            Import -> any (\symbol -> SymbolName (E.symbolName symbol) == name && case E.symbolSection symbol of
              E.Undefined -> symbol `elem` E.globalSymbols elf
              E.Absolute -> symbol `elem` E.globalSymbols elf || S.member (GuestAddress (E.symbolValue symbol)) linkedReferences
              _ -> False) (E.elfSymbols elf)
            _ -> defined name
      require (present /= absent) (if absent then FalseRemoval else MissingExport) (show (rowId row,imageId image,name))
    forM_ (evidenceAddresses evidence) $ \(GuestAddress address) -> require ((E.byteAt elf address /= Nothing) /= absent) (if absent then FalseRemoval else UnboundSeam) (show (rowId row,address))
    forM_ (evidenceTargets evidence) $ \target -> require ((S.member target linkedReferences) /= absent) (if absent then FalseRemoval else UnboundSeam) (show (rowId row,target))
    case rowComparison row of
      Just (ComparisonReceipt _ _ compared) | sameImageComparison (rowPredicates row) == Established -> require (compared == digest) StaleArtifact (show (rowId row))
      _ -> pure ()
  let declared = S.fromList (concatMap (evidenceSymbols . snd) active)
      seamNames = [SymbolName text | symbol <- E.globalSymbols elf, let text = E.symbolName symbol, not (rustItem text), E.symbolSection symbol /= E.Undefined, E.symbolSection symbol /= E.Absolute]
  forM_ seamNames $ \name -> require (S.member name declared) MissingDeclaration (show (imageId image,name))
  -- A reference may name an absolute import declared by its family or a layout label this image defines and its own
  -- publication rows declare: a linker end label such as a BSS endpoint lies one past its allocated section.
  let published = S.fromList [name | (_,evidence) <- active, evidenceKind evidence == Publication, name <- evidenceSymbols evidence]
      declaredTargets = S.fromList (concatMap (evidenceTargets . snd) active ++ map (GuestAddress . exceptionAddress) exceptions
        ++ [GuestAddress (E.symbolValue symbol) | symbol <- E.globalSymbols elf, E.symbolSection symbol == E.Absolute, SymbolName (E.symbolName symbol) `elem` imageImports image, S.member (SymbolName (E.symbolName symbol)) declared]
        ++ [GuestAddress (E.symbolValue symbol) | symbol <- E.globalSymbols elf, E.symbolSection symbol `notElem` [E.Undefined,E.Absolute], S.member (SymbolName (E.symbolName symbol)) published])
  let unexpected = [target | target@(GuestAddress address) <- S.toList linkedReferences, not (allocated address || S.member target declaredTargets)]
  require (null unexpected) UnexpectedImport (show (imageId image,unexpected))
  -- A constant-target dispatcher enters stock: each constant its calls carry is a declared stock target, never
  -- merely an address inside the image.
  let undeclaredDispatch = [target | target <- S.toList constantTargets, not (S.member target declaredTargets)]
  require (null undeclaredDispatch) UnexpectedImport (show (imageId image,"constant-target dispatcher" :: String,undeclaredDispatch))
  -- The range rule: a stock code address this image references, or a row declares, is a verified stock entry or one
  -- of the closed exceptions, each checked against the stock words the entries file carries; and every transfer
  -- target outside the image and outside the stock code ranges is the start of a global function of another image of
  -- the manifest. The image's own extent is not stock for it. Enforced on the images the manifest names; on the rest
  -- what it finds is reported, not refused.
  let entries = S.fromList (map entryAddress (entriesEntries stock))
      stockWords = M.fromList (entriesWords stock)
      excepted = S.fromList (map exceptionAddress exceptions)
      external address = not (LinkedReferences.ownExtent elf address)
      stockCode = [address | GuestAddress address <- S.toList linkedReferences ++ concatMap (evidenceTargets . snd) active, external address, inStockCode address]
      unranged = [address | address <- S.toList (LinkedReferences.linkedTransfers linked), external address, not (inStockCode address), not (ownedEntry address), not (S.member address excepted)]
      unverified = S.toList (S.fromList ([address | address <- stockCode, not (S.member address entries || S.member address excepted)] ++ unranged))
  -- A site exception's target set enters stock: each member is a verified stock entry, whether or not the range rule
  -- is enforced.
  let unentered = [(LinkedReferences.hex (LinkedReferences.exceptionSite exception),LinkedReferences.hex member) | exception <- siteExceptions, member <- LinkedReferences.exceptionTargets exception, not (S.member member entries)]
  require (null unentered) UnverifiedStockEntry (show (imageId image,"site exception target set (site, member)" :: String,unentered))
  when (imageRangeEnforced image) $ require (null unverified) UnverifiedStockEntry (show (imageId image,map LinkedReferences.hex unverified))
  forM_ exceptions $ \exception -> require (case exception of
      GuardContinuation address site -> address == site + 4 && M.member address stockWords && M.member site stockWords
      PatchSite address word -> M.lookup address stockWords == Just word
      CodeAsData address -> inStockCode address && M.member address stockWords) UnverifiedStockEntry (show (imageId image,exception))
  -- The argument words: a resolved stock entry that reads stack words receives at least the words it reads at every
  -- call whose count is traced; more are allowed, as the caller cleans up. The words read come from the deepest stack
  -- read on any path of the function, so a correct call whose arguments never take that path can be refused (resolved
  -- by a declared exception naming the condition, not by weakening the rule). The four register arguments are not
  -- checked.
  let entryWords = M.fromList [(entryAddress entry,entryStackWords entry) | entry <- entriesEntries stock]
      calls = LinkedReferences.dispatchCalls dispatch
      short = [(LinkedReferences.hex (LinkedReferences.callSite call),LinkedReferences.hex target,passed,wordsRead) | call <- calls, Just counts <- [LinkedReferences.callWords call], target <- LinkedReferences.resolvedTargets (LinkedReferences.callOutcome call), Just wordsRead <- [M.lookup target entryWords], wordsRead > 4, passed <- counts, passed < wordsRead]
  require (null short) UnverifiedStockEntry (show (imageId image,"argument words (site, target, passed, read)" :: String,short))
  forM_ [(row,evidence) | unit <- units, unitId unit `elem` imageUnits image, row <- unitRows unit, evidence <- rowEvidence row, evidenceKind evidence == Reference] $ \(row,evidence) ->
    forM_ (evidenceSymbols evidence) $ \name -> require (not (M.member name symbols)) ContradictorySeam (show (rowId row,imageId image,name))
  let stockTargets = S.fromList [address | GuestAddress address <- S.toList linkedReferences, external address]
      labels = [E.symbolValue symbol | symbol <- E.globalSymbols elf, E.symbolSection symbol `notElem` [E.Undefined,E.Absolute], S.member (SymbolName (E.symbolName symbol)) published]
      untracedCalls = [LinkedReferences.hex (LinkedReferences.callSite call) ++ ":" ++ LinkedReferences.callDispatcher call | call <- calls, any (not . allocated) (LinkedReferences.resolvedTargets (LinkedReferences.callOutcome call)), LinkedReferences.callWords call == Nothing]
      rowTargets = S.fromList [address | GuestAddress address <- concatMap (evidenceTargets . snd) active]
      dispatched = S.fromList (concatMap (LinkedReferences.resolvedTargets . LinkedReferences.callOutcome) calls)
      reach address
        | S.member address rowTargets = DeclaredTarget
        | S.member address dispatched = Dispatched
        | S.member address (LinkedReferences.linkedTransfers linked) = Transferred
        | otherwise = Held
  pure ImageOutcome
    { outcomeImage = imageId image, outcomeDigest = digest
    , outcomeRows = [RowOutcome (rowId row) (removalTruth (rowPredicates row)) (rowState row) | row <- participating]
    , outcomeTargets = stockTargets, outcomeExcepted = S.intersection stockTargets (S.fromList (map exceptionAddress exceptions ++ labels))
    , outcomeVariantOf = imageVariantOf image, outcomeUntraced = LinkedReferences.dispatchUntraced dispatch ++ untracedCalls
    , outcomeRangeEnforced = imageRangeEnforced image, outcomeRangeUnverified = unverified, outcomeRangeJudged = M.fromList [(address,reach address) | address <- stockCode]
    , outcomeUnjudged = S.fromList ([site | (site,_,_) <- LinkedReferences.dispatchOpaque dispatch] ++ [LinkedReferences.callSite call | call <- calls, LinkedReferences.Excepted _ [] <- [LinkedReferences.callOutcome call]])
    , outcomeTargetSets = [(S.fromList (LinkedReferences.exceptionBase exception),S.fromList (LinkedReferences.exceptionTargets exception)) | exception <- siteExceptions, not (null (LinkedReferences.exceptionTargets exception))] }
  where
    symbols = M.fromList [(SymbolName (E.symbolName symbol),symbol) | symbol <- E.elfSymbols elf, not (null (E.symbolName symbol))]
    defined name = maybe False ((/= E.Undefined) . E.symbolSection) (M.lookup name symbols)
    exported name = any (\symbol -> SymbolName (E.symbolName symbol) == name && case E.symbolSection symbol of
      E.InSection index -> index >= 0 && index < length (E.elfSections elf) && let section = E.elfSections elf !! index in E.sectionAllocated section && E.sectionAddress section <= E.symbolValue symbol && toInteger (E.symbolValue symbol) < toInteger (E.sectionAddress section) + toInteger (E.sectionSize section)
      _ -> False) (E.globalSymbols elf)
    actualImports = [SymbolName (E.symbolName symbol) | symbol <- E.globalSymbols elf, E.symbolSection symbol `elem` [E.Undefined,E.Absolute], not (null (E.symbolName symbol))]
    participating = [row | unit <- units, unitId unit `elem` imageUnits image, row <- unitRows unit, any ((== Just (imageId image)) . evidenceImage) (rowEvidence row)]
    active = [(row,evidence) | row <- participating, evidence <- rowEvidence row, evidenceImage evidence == Just (imageId image)]
    exceptions = concatMap (evidenceCodeExceptions . snd) active
    siteExceptions = concatMap (evidenceSiteExceptions . snd) active
    rustItem text = any (`isPrefixOf` text) ["_R","_ZN"]
    allocated = LinkedReferences.allocatedAddress elf
    inStockCode = inCode (codeIndex stock)
    forM_ = flip mapM_

referenceTargets :: [LinkedReferences.Dispatcher] -> [LinkedReferences.SiteException] -> E.Elf -> Either Refusal LinkedReferences.Linked
referenceTargets dispatchers exceptions elf = either (Left . Refusal UnboundSeam) Right (LinkedReferences.linkedReferences dispatchers exceptions elf)

checkAll :: FilePath -> [Unit] -> Manifest -> IO (Either Refusal [ImageOutcome])
checkAll root = checkAllWithBuildRoot root root

checkAllWithBuildRoot :: FilePath -> FilePath -> [Unit] -> Manifest -> IO (Either Refusal [ImageOutcome])
checkAllWithBuildRoot buildRoot root units manifest@(Manifest images references) = case validateCatalog units manifest of
  Left refusal -> pure (Left refusal)
  Right () -> do
    inventory <- I.discover buildRoot
    let stockPath = root </> "replacement/stock-entries.json"
    stockExists <- doesFileExist stockPath
    stock <- if stockExists then Right <$> readJson stockPath else pure (Left (Refusal MissingArtifact stockPath))
    let inventoryCheck = do
          mapM_ (\(I.InventoryUnit owner) -> require (UnitId owner `elem` map unitId units) MissingDeclaration ("firmware build unit: " ++ owner)) (I.firmwareUnits inventory)
          mapM_ (\(I.InventoryImage target) -> require (ImageId target `elem` map imageId images) MissingDeclaration ("Root composition input: " ++ target)) (I.rootImages inventory)
    referenceChecks <- mapM (\(ReferenceArtifact _ _ path _) -> present (resolve path)) references
    referenceRows <- mapM checkEvidence [evidence | unit <- units, row <- unitRows unit, evidence <- rowEvidence row, evidenceKind evidence == Reference]
    loaded <- forM images $ \image -> do
      let path = resolve (imageElf image)
      exists <- doesFileExist path
      bytes <- if exists then Just <$> readInput (256*1024*1024) path else pure Nothing
      pure (image,path,bytes)
    -- The start of every global function each image defines, with the images defining it.
    let owners = M.fromListWith (++) [(E.symbolValue symbol,[imageId image]) | (image,_,Just bytes) <- loaded, Right elf <- [E.parseElf bytes], symbol <- E.globalSymbols elf, E.symbolKind symbol == E.FunctionSymbol, E.InSection _ <- [E.symbolSection symbol]]
        ownedEntry image address = any (/= imageId image) (M.findWithDefault [] address owners)
    checks <- forM loaded $ \(image,path,found) -> do
      contracts <- mapM (present . resolve) (imageContracts image)
      pins <- mapM checkPin (imageQualified image)
      rowChecks <- mapM checkEvidence [evidence | unit <- units, row <- unitRows unit, evidence <- rowEvidence row, evidenceImage evidence == Just (imageId image)]
      comparisons <- mapM (checkComparison image) [receipt | unit <- units, row <- unitRows unit, Just receipt <- [rowComparison row], any ((== Just (imageId image)) . evidenceImage) (rowEvidence row)]
      pure $ case found of
        Nothing -> Left (Refusal MissingArtifact path)
        Just bytes -> do
          sequence_ contracts
          sequence_ pins
          sequence_ rowChecks
          sequence_ comparisons
          elf <- either (Left . Refusal InvalidCatalog) Right (E.parseElf bytes)
          entries <- stock
          checkImage entries (ownedEntry image) units image (digestBytes bytes) elf
    pure (inventoryCheck >> sequence_ referenceChecks >> sequence_ referenceRows >> sequence checks)
  where
    resolve (ContractPath path) = root </> path
    present path = do
      exists <- doesFileExist path
      pure (require exists MissingArtifact path)
    checkPin (PinnedArtifact path expected) = do
      exists <- doesFileExist (resolve path)
      if not exists then pure (Left (Refusal MissingArtifact (resolve path))) else do
        actual <- digestBytes <$> readInput (256*1024*1024) (resolve path)
        pure (require (actual == expected) StaleArtifact (resolve path))
    checkComparison image (ComparisonReceipt path expected expectedImage) = do
      pin <- checkPin (PinnedArtifact path expected)
      case pin of
        Left refusal -> pure (Left refusal)
        Right () -> do
          bytes <- readInput (16*1024*1024) (resolve path)
          pure $ do
            proof <- either (Left . Refusal FalseRemoval) Right (eitherDecodeStrict' bytes)
            let ComparisonProof target digest compared predicates accepted = proof
            require (target == imageId image && digest == expectedImage) StaleArtifact (resolve path)
            require (accepted && S.size (S.fromList compared) >= 2 && S.fromList compared == S.fromList (imageUnits image) && removalTruth predicates == Established) FalseRemoval (resolve path)
    checkEvidence evidence = maybe (pure (Right ())) (present . resolve) (evidenceContract evidence)

digestBytes :: B.ByteString -> Digest
digestBytes = Digest . SHA.sha256Hex . SHA.sha256

-- | Each image's symbols and references without dispatcher constants, and its dispatcher analysis
-- under the dispatchers its rows declare: every call with its outcome, the discovered dispatchers
-- and the refusals (no admission is performed).
inspectArtifacts :: FilePath -> [Unit] -> Manifest -> IO Value
inspectArtifacts root units (Manifest images _) = do
  artifacts <- forM images $ \image -> do
    let ContractPath path = imageElf image
        ImageId target = imageId image
        dispatchers = [d | unit <- units, row <- unitRows unit, evidence <- rowEvidence row, evidenceImage evidence == Just (imageId image), d <- evidenceDispatchers evidence]
        exceptions = [e | unit <- units, row <- unitRows unit, evidence <- rowEvidence row, evidenceImage evidence == Just (imageId image), e <- evidenceSiteExceptions evidence]
    bytes <- readInput (256*1024*1024) (root </> path)
    elf <- either H.failH pure (E.parseElf bytes)
    references <- either (H.failH . show) pure (S.map GuestAddress . LinkedReferences.linkedTargets <$> referenceTargets [] [] elf)
    dispatch <- either H.failH pure (LinkedReferences.dispatchAnalysis dispatchers exceptions elf)
    let Digest digest = digestBytes bytes
    pure (object ["image" .= target,"sha256" .= digest,"symbols" .= map symbolReport (E.elfSymbols elf),"global_symbols" .= map E.symbolName (E.globalSymbols elf),"reference_targets" .= [address | GuestAddress address <- S.toList references],"external_targets" .= [address | GuestAddress address <- S.toList references, not (LinkedReferences.allocatedAddress elf address)],"dispatch" .= dispatchReport dispatch])
  pure (object ["admission_performed" .= False,"artifacts" .= artifacts])
  where
    symbolReport symbol = object ["name" .= E.symbolName symbol,"value" .= E.symbolValue symbol,"kind" .= show (E.symbolKind symbol),"section" .= show (E.symbolSection symbol)]

-- | Per dispatcher: its calls by outcome, the resolved constants and every call with its site, caller,
-- outcome, the values its target register holds there and the argument words a resolved call passes;
-- then the discovered dispatchers, the indirect transfers to an unknown target outside the analysis,
-- the declared dispatchers whose word count is untraced, and the refusals.
dispatchReport :: LinkedReferences.Dispatch -> Value
dispatchReport (LinkedReferences.Dispatch calls discovered opaque untraced refusals) = object
  [ "dispatchers" .= [ object
      [ "symbol" .= name, "calls" .= length mine
      , "resolved" .= length [() | LinkedReferences.Resolved _ <- outcomes mine]
      , "forwarded" .= length [() | LinkedReferences.Forwarded <- outcomes mine]
      , "from_provenance" .= length [() | LinkedReferences.FromProvenance <- outcomes mine]
      , "kernel_internal" .= length [() | LinkedReferences.KernelInternal <- outcomes mine]
      , "refused" .= length [() | LinkedReferences.Refused _ <- outcomes mine]
      , "targets" .= S.toList (S.fromList (concatMap LinkedReferences.resolvedTargets (outcomes mine)))
      , "sites" .= map site mine ]
    | name <- S.toList (S.fromList (map LinkedReferences.callDispatcher calls))
    , let mine = [call | call <- calls, LinkedReferences.callDispatcher call == name] ]
  , "discovered" .= [object ["symbol" .= name, "register" .= register] | (name, register) <- discovered]
  , "opaque_transfers" .= [object ["site" .= LinkedReferences.hex address, "function" .= function, "target" .= held] | (address, function, held) <- opaque]
  , "untraced_word_counts" .= untraced
  , "refusals" .= refusals ]
  where
    outcomes = map LinkedReferences.callOutcome
    site call = object
      [ "site" .= LinkedReferences.hex (LinkedReferences.callSite call), "caller" .= LinkedReferences.callCaller call
      , "outcome" .= outcome (LinkedReferences.callOutcome call), "values" .= map LinkedReferences.describeValue (LinkedReferences.callValues call)
      , "registers" .= map (map LinkedReferences.describeValue) (LinkedReferences.callRegisters call)
      , "words" .= LinkedReferences.callWords call ]
    outcome result = case result of
      LinkedReferences.Resolved _ -> "resolved" :: String
      LinkedReferences.Forwarded -> "forwarded"
      LinkedReferences.FromProvenance -> "from-provenance"
      LinkedReferences.KernelInternal -> "kernel-internal"
      LinkedReferences.Excepted reading targets -> "site exception: " ++ reading ++ concatMap ((' ' :) . LinkedReferences.hex) targets
      LinkedReferences.Refused why -> "refused: " ++ why

renderRegister :: [Unit] -> Manifest -> String
renderRegister units (Manifest images references) = unlines $
  ["# Shim register", "", "[Replacement index](README.md). Generated from owning-unit `shims.json` declarations and `shim-images.json` by `//replacement/shim_check:shim-check`. Edit declaration data, not this presentation.", "", "A removal requires established caller closure, direct owned API use and a qualified comparison of both sides in the same checked image. Ownership alone establishes none of these predicates. Link admission is not removal acceptance. Reference-only families remain required and are not checked production coverage.", "", "## Linked compositions", "", "The range rule (every stock code address an image references is a verified stock entry or a declared exception, and every other transfer out of it enters another image of the manifest) refuses the images marked enforced; on the rest the gate reports what it finds. An image owns its allocated sections, the bytes the composition writes, and a section's end only where the image itself defines a non-absolute label there: a gap between its sections stays stock even where a load segment spans it, and the address after its bytes is not its own. An image is not considered for a camera run unless the range rule is enforced on it.", "", "| Image | Classification | Owning units | Bound families | Range rule |", "| --- | --- | --- | --- | --- |"] ++
  [table [imageName (imageId image),show (imageClass image),intercalate ", " (map unitName (imageUnits image)),show (length [() | unit <- units, row <- unitRows unit, any ((== Just (imageId image)) . evidenceImage) (rowEvidence row)]),if imageRangeEnforced image then "enforced" else "reported"] | image <- images] ++
  ["", "## Nonlinked and frozen references", "", "| Artifact | Owning units | Classification requirement |", "| --- | --- | --- |"] ++
  [table [imageName target,intercalate ", " (map unitName owners),reason] | ReferenceArtifact target owners _ reason <- references] ++
  ["", "## Owned on both sides", "", "These rows are derived from the C-ABI bridge declarations. Each removal predicate remains independent of the ownership column.", "", "| Unit | Family | State | Removal predicate |", "| --- | --- | --- | --- |"] ++
  [table [unitName (unitId unit),rowShim row,stateName (rowState row),truthName (removalTruth (rowPredicates row))] | unit <- units, row <- unitRows unit, rowKind row == OwnedBridge] ++
  [""] ++ concatMap renderUnit (sortOn unitId units)
  where
    renderUnit unit = ["## " ++ unitName (unitId unit), "", unitSummary unit, "", "Classification: `" ++ unitClassName (unitClass unit) ++ "`. [Declarations](" ++ unitName (unitId unit) ++ "/shims.json).", "", "| Shim | Kind | Other side | Owned now | Removal condition | State | Removal predicate | Evidence |", "| --- | --- | --- | --- | --- | --- | --- | --- |"] ++ map renderRow (unitRows unit) ++ [""]
    renderRow row = table [rowShim row,kindName (rowKind row),rowOther row,ownedName (rowOwned row),rowRemoval row,stateName (rowState row),truthName (removalTruth (rowPredicates row)),intercalate "; " (map renderEvidence (rowEvidence row))]
    renderEvidence evidence = case evidenceImage evidence of
      Nothing -> "reference-only: " ++ evidenceRequirement evidence
      Just target -> imageName target ++ " (" ++ show (evidenceKind evidence) ++ ", " ++ show (length (evidenceSymbols evidence)) ++ " symbols, " ++ show (length (evidenceTargets evidence)) ++ " definite references)"
    table fields = "| " ++ intercalate " | " (map escape fields) ++ " |"
    escape = concatMap (\c -> if c == '|' then "&#124;" else [c])
    unitName (UnitId name) = name
    imageName (ImageId name) = "`" ++ name ++ "`"
    ownedName NotOwned = "no"
    ownedName PartlyOwned = "partly"
    ownedName Owned = "yes"
    unitClassName LinkedUnit = "linked"
    unitClassName ReferenceUnit = "reference-only"
    unitClassName ModuleUnit = "module"

report :: Either Refusal [ImageOutcome] -> Value
report (Left (Refusal code detail)) = object ["link_admitted" .= False,"code" .= show code,"detail" .= detail]
report (Right outcomes) = object ["link_admitted" .= True,"removal_closed" .= (not (null outcomes) && all imageClosed outcomes),"images" .= map imageReport outcomes]
  where
    imageClosed outcome = all (\(RowOutcome _ _ state) -> state == Removed) (outcomeRows outcome)
    imageReport outcome = let ImageId name = outcomeImage outcome; Digest digest = outcomeDigest outcome; rows = outcomeRows outcome in object
      (["image" .= name,"sha256" .= digest,"remaining_shims" .= length [() | RowOutcome _ _ state <- rows,state /= Removed],"rows" .= map rowReport rows,"untraced_word_counts" .= outcomeUntraced outcome
       ,"range_rule" .= object ["enforced" .= outcomeRangeEnforced outcome,"count" .= length (outcomeRangeUnverified outcome),"unverified" .= map LinkedReferences.hex (outcomeRangeUnverified outcome),"judged" .= judgedReport (outcomeRangeJudged outcome)]] ++ variant outcome)
    -- The judged addresses: their number, those rows declare as targets, and the rest by how the image reaches them.
    judgedReport judged = object
      [ "count" .= M.size judged, "declared_targets" .= M.size (M.filter (== DeclaredTarget) judged)
      , "undeclared" .= object [label .= object ["count" .= length addresses, "addresses" .= map LinkedReferences.hex addresses] | (label,reach) <- [("dispatched",Dispatched),("transferred",Transferred),("held",Held)], let addresses = M.keys (M.filter (== reach) judged)] ]
    -- A variant's stock targets against its base's: those it adds and those it drops, each apart from the addresses
    -- the declaring image's rows give as code exceptions or published labels. Of the rest of the adds, the members
    -- of a target set whose base sites are each a site the base reaches unjudged are counted apart: the base reaches
    -- them too, where the gate does not see it. `adds` is what remains.
    variant outcome = case (outcomeVariantOf outcome,[base | base <- outcomes, Just (outcomeImage base) == outcomeVariantOf outcome]) of
      (Just (ImageId baseName),base : _) ->
        let open excepted set = S.difference set excepted
            declared excepted set = S.intersection set excepted
            hexes = map LinkedReferences.hex . S.toList
            adds = S.difference (outcomeTargets outcome) (outcomeTargets base)
            drops = S.difference (outcomeTargets base) (outcomeTargets outcome)
            unjudgedInBase = S.unions [members | (sites,members) <- outcomeTargetSets outcome, not (S.null sites), sites `S.isSubsetOf` outcomeUnjudged base]
            addsDeclared = declared (outcomeExcepted outcome) adds
            addsUnjudged = S.intersection (open (outcomeExcepted outcome) adds) unjudgedInBase
            addsOther = S.difference (open (outcomeExcepted outcome) adds) unjudgedInBase
         in ["variant" .= object ["base" .= baseName,"adds" .= hexes addsOther,"adds_declared" .= hexes addsDeclared,"adds_unjudged_in_base" .= hexes addsUnjudged
              ,"add_counts" .= object ["declared" .= S.size addsDeclared,"unjudged_in_base" .= S.size addsUnjudged,"other" .= S.size addsOther]
              ,"drops" .= hexes (open (outcomeExcepted base) drops),"drops_declared" .= hexes (declared (outcomeExcepted base) drops)]]
      _ -> []
    rowReport (RowOutcome (ShimId name) truth state) = object ["id" .= name,"removal" .= truthName truth,"state" .= stateName state]
