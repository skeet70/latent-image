{-# LANGUAGE OverloadedStrings #-}

-- | Admission, staging and restore of the aggregate platform image over the
-- declared retired-carrier union.
module Replacement.RtosPlatform.Artifact
  ( CanonicalSource (..)
  , Linked (..)
  , Admitted (..)
  , RetainedScope (..)
  , DomainAdmitted (..)
  , Staged (..)
  , BankEntryRow (..)
  , StageError (..)
  , canonicalSource
  , requirePinned
  , admit
  , admitLinked
  , retainedScope
  , rootStockRuns
  , stage
  , restore
  , installCarrier
  , admitRetained
  , admitOwnedReferences
  , admitOwnedLinks
  , prunedOwnedReferences
  , RetainedImages (..)
  , EncodingTable (..)
  , encodingTables
  , pinRetainedImages
  , retainedUses
  , bankBodyUses
  , confineChanges
  , stagedLoader
  , containedLoader
  , contractValue
  ) where

import Control.Monad (forM, forM_, unless, when)
import Data.Aeson (Value, object, (.=))
import Data.Bits (complement)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Char (isDigit)
import Data.List (find, isPrefixOf, isSuffixOf)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import qualified Emulation.Sha256 as SHA
import qualified FujiAF.FirstStage as F
import qualified FujiAF.UpdateContainer as U
import Numeric (readHex)
import Replacement.RtosOwnFirst.Frame (Frame, FrameError, framesWith, OwnedCode (..))
import Replacement.RtosOwnFirst.Regions (Domain (..), Extent (..), GuestAddress (..), domains, domainLabel, domainLoaderBase, domainLoaderId, domainLoaderSize, extentBytes, extentContains, hexText)
import qualified Replacement.RtosPlatform.Aggregate as A
import Replacement.RtosPlatform.Bank
import Replacement.RtosPlatform.Retained
import Replacement.RtosPlatform.Union

data CanonicalSource = CanonicalSource
  { sourceDat :: B.ByteString
  , sourceParsed :: U.Parsed
  , sourceLoaders :: M.Map Domain B.ByteString
  }

data Linked = Linked
  { linkedBinA :: B.ByteString
  , linkedSymbolsA :: B.ByteString
  , linkedDisasmA :: B.ByteString
  , linkedPlacementsA :: [(Word32, Int)]
  , linkedOwnedA :: OwnedLink
  , linkedBinB :: B.ByteString
  , linkedSymbolsB :: B.ByteString
  , linkedDisasmB :: B.ByteString
  , linkedPlacementsB :: [(Word32, Int)]
  , linkedOwnedB :: OwnedLink
  , linkedBankSymbols :: B.ByteString
  }

data DomainAdmitted = DomainAdmitted
  { domainSymbols :: [F.Symbol]
  , domainInstalled :: [(Extent, B.ByteString)]
  , domainFrames :: M.Map GuestAddress Frame
  , domainFramePremises :: [String]
  }

data Admitted = Admitted
  { admittedUnion :: Union
  , admittedSource :: CanonicalSource
  , admittedLinked :: Linked
  , admittedDomains :: M.Map Domain DomainAdmitted
  , admittedBankVeneers :: [AdmittedVeneer]
  , admittedScope :: RetainedScope
  }

-- | A bank-entry word the platform stage leaves at its source value; the fixed-image stager
-- publishes it with the bank body.
data BankEntryRow = BankEntryRow
  { bankRowAddress :: GuestAddress
  , bankRowOld :: Word32
  , bankRowNew :: Word32
  }
  deriving (Eq, Show)

data Staged = Staged
  { stagedAdmitted :: Admitted
  , stagedDat :: B.ByteString
  , stagedLoaders :: M.Map Domain B.ByteString
  , stagedBankEntries :: [BankEntryRow]
  }

data StageError
  = ContainerRejected
  | SegmentRejected Domain
  | LoaderMismatch Domain
  | SourceUnpinned String
  | FitRejected FitError
  | SymbolsUnparsed Domain
  | EntryMissing Domain Entry
  | EntryMoved Domain Entry GuestAddress
  | VeneerSize Domain Entry Int
  | SymbolOutsideCarrier Domain String GuestAddress Int
  | DemandMissing Domain Demand
  | DemandSize Domain Demand Int
  | DataSymbol Domain String
  | SlackNotFillOrZero Domain GuestAddress
  | ExternalCall Domain GuestAddress
  | FrameRejected Domain GuestAddress FrameError
  | ChangeOutside Int
  | StagedLoaderMismatch Domain
  | PatchRejected String
  | RestoreMismatch
  | ScratchExternal Domain External
  | BankRejected BankError
  | RetainedReference Domain Reference
  | LoaderVeneerTarget Domain Entry
  | StockImageUnpinned GuestAddress
  | PlacementOutsideCarrier Domain GuestAddress Int
  | OwnedPrunedReference Domain Reference
  | LinkedImageMismatch Domain GuestAddress
  | BankBodySize Int
  | EncodingTableUnchecked String
  | EncodingTableRelocation String GuestAddress
  deriving (Eq, Show)

require :: Bool -> StageError -> Either StageError ()
require ok err = unless ok (Left err)

sha :: B.ByteString -> String
sha = SHA.sha256Hex . SHA.sha256

canonicalSource :: B.ByteString -> B.ByteString -> B.ByteString -> Either StageError CanonicalSource
canonicalSource dat loaderA loaderB = do
  parsed <- either (const (Left ContainerRejected)) Right (U.parseContainer dat)
  require (U.rebuildContainer parsed (U.parsedParts parsed) == Right dat) ContainerRejected
  loaders <- forM domains $ \domain -> (,) domain <$> containedLoader (U.parsedParts parsed) domain
  let given = M.fromList (zip domains [loaderA, loaderB])
      contained = M.fromList loaders
  forM_ domains $ \domain -> require (given M.! domain == contained M.! domain) (LoaderMismatch domain)
  pure (CanonicalSource dat parsed contained)

requirePinned :: CanonicalSource -> Either StageError ()
requirePinned source =
  require (sha (sourceDat source) == "43d67afa1a2bc9ae8481bc0acf02cb085ed0f515122dcbd26addcae102cd1490") (SourceUnpinned "dat")
    >> require (sha (sourceLoaders source M.! DomainA) == "21366ffff7cebc6176b8a8125bf3a9974835a51070a58ea325f7eed8aabd8882") (SourceUnpinned "loader-a")
    >> require (sha (sourceLoaders source M.! DomainB) == "8fb0c322a22443a3783cdab9071db17212a5629f6375646218ac1e043dc672ec") (SourceUnpinned "loader-b")

segmentOf :: U.Parts -> Domain -> Either StageError U.SegmentEntry
segmentOf parts domain = do
  segment <- case filter ((== domainLoaderId domain) . U.segId) (U.partSegments parts) of
    [found] -> Right found
    _ -> Left (SegmentRejected domain)
  let GuestAddress base = domainLoaderBase domain
      size = fromIntegral (U.segSize segment)
  require (U.segLoad segment == base && size == domainLoaderSize domain && fromIntegral (U.segFlash segment) + size <= B.length (U.partPreTable parts)) (SegmentRejected domain)
  pure segment

containedLoader :: U.Parts -> Domain -> Either StageError B.ByteString
containedLoader parts domain = do
  segment <- segmentOf parts domain
  pure (B.map complement (B.take (fromIntegral (U.segSize segment)) (B.drop (fromIntegral (U.segFlash segment)) (U.partPreTable parts))))

symbolRows :: Domain -> B.ByteString -> Either StageError [F.Symbol]
symbolRows domain bytes = either (const (Left (SymbolsUnparsed domain))) Right (F.parseSymbols bytes)

-- | Non-absolute symbols whose nm type letter is data.
dataSymbols :: B.ByteString -> [String]
dataSymbols bytes =
  [ C.unpack name
  | row <- C.lines bytes
  , [_, _, kind, name] <- [C.words row]
  , C.unpack kind `elem` ["d", "D", "b", "B"]
  ]

addressOf :: Domain -> [F.Symbol] -> String -> Either StageError GuestAddress
addressOf domain symbols name = case [GuestAddress (F.symbolAddress s) | s <- symbols, F.symbolName s == name] of
  [at] -> Right at
  _ -> Left (SymbolsUnparsed domain)

slice :: GuestAddress -> Extent -> B.ByteString -> B.ByteString
slice (GuestAddress base) extent@(Extent (GuestAddress start) _) =
  B.take (extentBytes extent) . B.drop (fromIntegral (start - base))

put :: GuestAddress -> Extent -> B.ByteString -> B.ByteString -> B.ByteString
put (GuestAddress base) extent@(Extent (GuestAddress start) _) replacement original =
  let at = fromIntegral (start - base) in B.take at original <> replacement <> B.drop (at + extentBytes extent) original

installCarrier :: Domain -> Word32 -> [F.Symbol] -> [(Word32, Int)] -> B.ByteString -> Extent -> Either StageError B.ByteString
installCarrier domain fill symbols placements raw extent = do
  let padded = raw <> B.replicate (extentBytes extent - B.length raw) 0
      spans = [(F.symbolAddress s, F.symbolAddress s + F.symbolSize s) | s <- symbols, F.symbolSize s > 0]
      covered at = any (\(lo, hi) -> lo <= at && at < hi) spans
        || any (\(lo, len) -> lo <= at && at < lo + fromIntegral len) placements
      words32 = [U.word32At padded off | off <- [0, 4 .. extentBytes extent - 4]]
      fillBytes = U.putWord32 fill
      byteCovered off = covered (startAddress + fromIntegral off)
      slackByteValid off = B.index padded off == 0 || B.index padded off == B.index fillBytes (off `mod` 4)
      installedByte off = if byteCovered off then B.index padded off else B.index fillBytes (off `mod` 4)
  forM_ (zip [0, 4 .. extentBytes extent - 4] words32) $ \(off, word) -> do
    let offsets = [off .. off + 3]
        valid = if any byteCovered offsets then all (\at -> byteCovered at || slackByteValid at) offsets else word == 0 || word == fill
    when (not valid) (Left (SlackNotFillOrZero domain (GuestAddress (startAddress + fromIntegral off))))
  pure (B.pack (map installedByte [0 .. extentBytes extent - 1]))
  where
    GuestAddress startAddress = extentStart extent

withinRun :: Domain -> [Extent] -> F.Symbol -> Either StageError ()
withinRun domain runs_ symbol =
  let lo = F.symbolAddress symbol
      hi = toInteger lo + toInteger (F.symbolSize symbol)
      inside (Extent (GuestAddress start) (GuestAddress end)) = lo >= start && hi <= toInteger end && (F.symbolSize symbol == 0 || lo < end)
  in require (any inside runs_) (SymbolOutsideCarrier domain (F.symbolName symbol) (GuestAddress lo) (fromIntegral (F.symbolSize symbol)))

hexTarget :: B.ByteString -> Maybe Word32
hexTarget text = case C.unpack text of
  '0' : 'x' : digits | not (null digits) && all isDigit digits -> case readHex digits of
    [(value, "")] | value <= toInteger (maxBound :: Word32) -> Just (fromInteger value)
    _ -> Nothing
  _ -> Nothing

-- | Targets of direct branches and calls to an absolute address.
branchTargets :: B.ByteString -> [Word32]
branchTargets text = concatMap line (C.lines text)
  where
    line raw = case C.words (C.dropWhile (== ' ') raw) of
      (addr : rest) | not (C.null addr) && C.last addr == ':' -> case rest of
        (op : operand : _)
          | op == "b" || op == "bl" || op == "blx" -> maybe [] pure (hexTarget operand)
        _ -> []
      _ -> []

kernelCarrier :: Group -> Bool
kernelCarrier group = group `elem` [Timer, IrqCache, KernelStartup, KernelEarly]

-- | Per domain, the loader bytes a retained reference must not reach.
newtype RetainedScope = RetainedScope (M.Map Domain [Extent])
  deriving (Eq, Show)

-- | Kernel carriers, pruned entry words without stock protection, and every word Root left
-- stock that the pooled loader changes. Root left a word stock when all four of its bytes equal
-- stock in the pinned Root staged image. A retained reference covers every word its bytes overlap.
retainedScope :: Union -> M.Map Domain B.ByteString -> M.Map Domain B.ByteString -> RetainedScope
retainedScope union stock pooled = RetainedScope (M.fromList [(domain, scope domain) | domain <- domains])
  where
    scope domain =
      let dm = domainMap union domain
          GuestAddress base = mapBase dm
          wordAt bytes at = B.take 4 (B.drop (fromIntegral (at - base)) bytes)
          changed at = wordAt (stock M.! domain) at /= wordAt (pooled M.! domain) at
       in map carrierExtent (filter (kernelCarrier . carrierGroup) (mapCarriers dm))
            ++ [Extent at (GuestAddress (word + 4)) | at@(GuestAddress word) <- mapPrunedEntries dm, at `notElem` mapStockWords dm]
            ++ coalesceWords [at | Extent (GuestAddress lo) (GuestAddress hi) <- mapRootStock dm, at <- [lo, lo + 4 .. hi - 4], changed at]

-- | Word runs of each loader that hold all four stock bytes in the pinned Root staged image.
rootStockRuns :: CanonicalSource -> CanonicalSource -> Either StageError (M.Map Domain [Extent])
rootStockRuns stock root = do
  requirePinned stock
  let RootStockSource dat loaderA loaderB = rootStockSource
  require (sha (sourceDat root) == dat) (SourceUnpinned "root dat")
  require (sha (sourceLoaders root M.! DomainA) == loaderA) (SourceUnpinned "root loader-a")
  require (sha (sourceLoaders root M.! DomainB) == loaderB) (SourceUnpinned "root loader-b")
  pure $ M.fromList
    [ (domain, coalesceWords [base + fromIntegral off | off <- [0, 4 .. B.length s - 4], B.take 4 (B.drop off s) == B.take 4 (B.drop off r)])
    | domain <- domains
    , let s = sourceLoaders stock M.! domain
          r = sourceLoaders root M.! domain
          GuestAddress base = domainLoaderBase domain
    ]

coalesceWords :: [Word32] -> [Extent]
coalesceWords = foldr join []
  where
    join at (Extent (GuestAddress lo) hi : rest) | at + 4 == lo = Extent (GuestAddress at) hi : rest
    join at extents = Extent (GuestAddress at) (GuestAddress (at + 4)) : extents

admitRetained :: RetainedScope -> Union -> GuestAddress -> B.ByteString -> Either StageError ()
admitRetained scope union base bytes = case retainedUses scope union base bytes of
  [] -> Right ()
  (domain, use) : _ -> Left (RetainedReference domain use)

-- | The stock images 4, 5 and 6 at their load addresses, the fixed bank body, and the bank link's relocation
-- sites when its ELF is given.
data RetainedImages = RetainedImages
  { retainedStockImages :: [(GuestAddress, B.ByteString)]
  , retainedBankBody :: B.ByteString
  , retainedBankRelocations :: Maybe (S.Set GuestAddress)
  }

-- | Requires the pinned X-M1 1.50 images 4, 5 and 6.
pinRetainedImages :: B.ByteString -> B.ByteString -> B.ByteString -> B.ByteString -> Maybe (S.Set GuestAddress) -> Either StageError RetainedImages
pinRetainedImages image4 image5 image6 bankBody relocations = do
  let images = [(0x61c400, "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16", image4),
                (0xbf1a00, "3cd501c07533938ae4d9347616986fd1649005a588c36b5abf05e36ef4fd892a", image5),
                (0x1100000, "ee211bdaad39005b4f72e3443a76ca194905381a967cab787d6a4ef14e2d889d", image6)]
  forM_ images $ \(address, digest, bytes) -> require (sha bytes == digest) (StockImageUnpinned (GuestAddress address))
  pure (RetainedImages [(GuestAddress address, bytes) | (address, _, bytes) <- images] bankBody relocations)

-- | An owned bank static whose words are encodings, not addresses, named by its Rust path.
data EncodingTable = EncodingTable
  { encodingPath :: [String]
  , encodingElement :: String
  , encodingReason :: String
  }

encodingTables :: [EncodingTable]
encodingTables =
  [ EncodingTable ["xm1_property_service", "property_table", "PROPERTIES"] "table::Entry"
      "Entry.0 packs a property's kind, bit field, bank offset and default (property_service/src/table.rs Entry::kind)"
  , EncodingTable ["xm1_property_service", "property_table", "SPECIALS"] "table::Special"
      "Special.0 packs a field's layout, bank offset and constant, Special.1 its default source and hook (property_service/src/table.rs Special::field)"
  ]

encodingName :: EncodingTable -> String
encodingName = foldr1 (\left right -> left ++ "::" ++ right) . encodingPath

-- | The extent of each declared table the bank links, matched on the v0 mangling of its path.
encodingExtents :: Bank -> [(EncodingTable, Extent)]
encodingExtents bank =
  [ (table, Extent (GuestAddress (F.symbolAddress symbol)) (GuestAddress (F.symbolAddress symbol + fromIntegral (F.symbolSize symbol))))
  | table <- encodingTables
  , symbol <- bankSymbols bank
  , F.symbolSize symbol > 0
  , "_R" `isPrefixOf` F.symbolName symbol
  , concatMap (\identifier -> show (length identifier) ++ identifier) (encodingPath table) `isSuffixOf` F.symbolName symbol
  ]

-- | Retained references from the bank body. A declared encoding table's words are not read as addresses;
-- a relocation inside one refuses, and so does a declared table when the bank's relocations are not given.
bankBodyUses :: RetainedScope -> Union -> Bank -> RetainedImages -> Either StageError [(Domain, Reference)]
bankBodyUses scope union bank images = do
  let tables = encodingExtents bank
  forM_ tables $ \(table, extent) -> case retainedBankRelocations images of
    Nothing -> Left (EncodingTableUnchecked (encodingName table))
    Just sites -> case S.lookupGE (extentStart extent) sites of
      Just site | extentContains extent site -> Left (EncodingTableRelocation (encodingName table) site)
      _ -> Right ()
  pure [ hit
       | hit@(_, use) <- retainedUses scope union (GuestAddress (bankStart bank)) (retainedBankBody images)
       , not (any ((`extentContains` referenceSource use) . snd) tables)
       ]

-- | Owned references whose bytes overlap a pruned entry's word.
prunedOwnedReferences :: [GuestAddress] -> OwnedLink -> [Reference]
prunedOwnedReferences pruned link =
  [use | use <- ownedReferences link, any (overlaps (referenceBytes use)) spans]
  where
    spans = [Extent at (GuestAddress (word + 4)) | at@(GuestAddress word) <- pruned]
    overlaps (Extent start end) (Extent low high) = start < high && low < end

admitOwnedReferences :: Domain -> [GuestAddress] -> OwnedLink -> Either StageError ()
admitOwnedReferences domain pruned link = case prunedOwnedReferences pruned link of
  [] -> Right ()
  use : _ -> Left (OwnedPrunedReference domain use)

-- | Callers run this before the rest of their staging; `admit` repeats it on the linked images.
admitOwnedLinks :: Union -> OwnedLink -> OwnedLink -> Either StageError ()
admitOwnedLinks union linkA linkB = forM_ [(DomainA, linkA), (DomainB, linkB)] $ \(domain, owned) ->
  admitOwnedReferences domain (mapPrunedEntries (domainMap union domain)) owned

retainedUses :: RetainedScope -> Union -> GuestAddress -> B.ByteString -> [(Domain, Reference)]
retainedUses (RetainedScope scope) union base bytes =
  [(domain, use) | domain <- domains, use <- retainedReferences (scope M.! domain) entries replaced base bytes]
  where
    maps = map (domainMap union) domains
    entries = concatMap (map entryAddress . activeEntries) maps
    replaced = concatMap (map carrierExtent . mapCarriers) maps

-- | Refuses a retained reference into the scope from either stock loader, the stock images or the bank body.
admit :: Union -> CanonicalSource -> Linked -> RetainedImages -> Either StageError Admitted
admit union source linked images = do
  admitted <- admitLinked union source linked
  bank <- either (Left . BankRejected) Right (parseBank (linkedBankSymbols linked))
  require (B.length (retainedBankBody images) == fromIntegral (bankEnd bank - bankStart bank)) (BankBodySize (B.length (retainedBankBody images)))
  forM_ ([(domainLoaderBase domain, sourceLoaders source M.! domain) | domain <- domains] ++ retainedStockImages images) $ \(base, bytes) ->
    admitRetained (admittedScope admitted) union base bytes
  bankUses <- bankBodyUses (admittedScope admitted) union bank images
  case bankUses of
    [] -> pure ()
    (domain, use) : _ -> Left (RetainedReference domain use)
  pure admitted

admitLinked :: Union -> CanonicalSource -> Linked -> Either StageError Admitted
admitLinked union source linked = do
  forM_ domains $ \domain ->
    forM_ (mapExternals (domainMap union domain)) $ \external ->
      case externalKind external of
        ScratchEntry -> Left (ScratchExternal domain external)
        _ -> pure ()
  forM_ domains $ \domain -> either (Left . FitRejected) Right (fit (domainMap union domain))
  bank <- either (Left . BankRejected) Right (parseBank (linkedBankSymbols linked))
  let linkedVeneer domain entry =
        let GuestAddress at = entryAddress entry
            GuestAddress base = minimum (map (extentStart . carrierExtent) (mapCarriers (domainMap union domain)))
            bin = if domain == DomainA then linkedBinA linked else linkedBinB linked
         in Veneer domain (entryAddress entry) (U.word32At bin (fromIntegral (at - base)))
  bankVeneers <- either (Left . BankRejected) Right
    (admitVeneers union bank [linkedVeneer domain entry | domain <- domains, entry <- bankEntries union domain])
  admitted <- forM domains $ \domain -> do
    let dm = domainMap union domain
        linkedBin = if domain == DomainA then linkedBinA linked else linkedBinB linked
        linkedSymbols = if domain == DomainA then linkedSymbolsA linked else linkedSymbolsB linked
        linkedDisasm = if domain == DomainA then linkedDisasmA linked else linkedDisasmB linked
        placements = if domain == DomainA then linkedPlacementsA linked else linkedPlacementsB linked
        binBase = minimum (map (extentStart . carrierExtent) (mapCarriers dm))
        bin = linkedBin
        runExtents = runs dm
    symbols <- symbolRows domain linkedSymbols
    forM_ (dataSymbols linkedSymbols) $ \name -> Left (DataSymbol domain name)
    forM_ (activeEntries dm) $ \entry -> do
      at <- addressOf domain symbols (entryVeneer entry)
      require (at == entryAddress entry) (EntryMoved domain entry at)
      let veneer = [s | s <- symbols, F.symbolName s == entryVeneer entry]
      forM_ veneer $ \s -> require (F.symbolSize s == 4) (VeneerSize domain entry (fromIntegral (F.symbolSize s)))
      when (entryBody entry == A.LoaderBody && entryGroup entry `elem` [IrqCache, KernelStartup]) $ do
        let GuestAddress address = at
            GuestAddress first = binBase
            matching = [F.symbolAddress s | s <- symbols, F.symbolName s == entrySymbol entry, F.symbolSize s > 0]
            word = U.word32At bin (fromIntegral (address - first))
        require (case matching of [target] -> branchTarget address word == Just target; _ -> False)
          (LoaderVeneerTarget domain entry)
    let veneers = [entryVeneer e | e <- activeEntries dm]
    forM_ (filter (\s -> F.symbolSize s > 0 && F.symbolName s `notElem` veneers) symbols) $ \s -> withinRun domain runExtents s
    forM_ placements $ \(at, count) -> do
      let lastExclusive = toInteger at + toInteger count
          GuestAddress origin = binBase
          inside (Extent (GuestAddress start) (GuestAddress end)) = start <= at && lastExclusive <= toInteger end
      require (count > 0 && any inside runExtents && lastExclusive - toInteger origin <= toInteger (B.length bin))
        (PlacementOutsideCarrier domain (GuestAddress at) count)
    let owned = if domain == DomainA then linkedOwnedA linked else linkedOwnedB linked
        GuestAddress origin = binBase
    forM_ (ownedSections owned) $ \(at@(GuestAddress address), bytes) ->
      require (address >= origin && B.take (B.length bytes) (B.drop (fromIntegral (address - origin)) bin) == bytes)
        (LinkedImageMismatch domain at)
    admitOwnedReferences domain (mapPrunedEntries dm) owned
    forM_ (mapDemand dm) $ \d -> case [s | s <- symbols, F.symbolName s == demandSymbol d] of
      [] -> Left (DemandMissing domain d)
      (s : _) -> require (fromIntegral (F.symbolSize s) == demandBytes d) (DemandSize domain d (fromIntegral (F.symbolSize s)))
    installed <- forM (mapCarriers dm) $ \c -> do
      let extent = carrierExtent c
      bytes <- installCarrier domain (unionFill union) symbols placements (slice binBase extent bin) extent
      pure (extent, bytes)
    let bankTargets = [admittedTarget v | v <- bankVeneers, veneerDomain (admittedVeneer v) == domain]
    forM_ (branchTargets linkedDisasm) $ \target ->
      let inUnion = any (\c -> extentContains (carrierExtent c) (GuestAddress target)) (mapCarriers dm)
          declared = [e | e <- mapExternals dm, externalAddress e == GuestAddress target]
      in unless (inUnion || not (null declared) || target `elem` bankTargets) (Left (ExternalCall domain (GuestAddress target)))
    let bodyEntries =
          [ F.symbolAddress s
          | e <- mapEntries dm
          , entryBody e == A.LoaderBody
          , s <- symbols
          , F.symbolName s == entrySymbol e
          ]
        externals = S.fromList [addr | e <- mapExternals dm, let GuestAddress addr = externalAddress e]
        walkedResult = framesWith externals (OwnedCode binBase bin runExtents) (map GuestAddress bodyEntries)
    (walked, premises) <- case walkedResult of
      Left err -> pure (M.empty, [show err])
      Right (walkedFrames, externalEdges) -> pure (walkedFrames, map show externalEdges)
    pure (domain, DomainAdmitted symbols installed walked premises)
  let domainsAdmitted = M.fromList admitted
      installedLoader domain =
        pooledLoader (domainMap union domain) (sourceLoaders source M.! domain) (domainInstalled (domainsAdmitted M.! domain))
  pure (Admitted union source linked domainsAdmitted bankVeneers
    (retainedScope union (sourceLoaders source) (M.fromList [(domain, installedLoader domain) | domain <- domains])))

-- | The stock loader with each carrier replaced by its installed bytes.
pooledLoader :: DomainMap -> B.ByteString -> [(Extent, B.ByteString)] -> B.ByteString
pooledLoader dm = foldl (\bytes (extent, ownedBytes) -> put (mapBase dm) extent ownedBytes bytes)

stage :: Admitted -> Either StageError Staged
stage admitted = do
  let source = admittedSource admitted
      union = admittedUnion admitted
  owned <- forM domains $ \domain -> do
    let dm = domainMap union domain
        base = mapBase dm
        stock = sourceLoaders source M.! domain
        loader = pooledLoader dm stock (domainInstalled (admittedDomains admitted M.! domain))
        GuestAddress loaderBase = base
        sourceWord (GuestAddress at) = B.take 4 (B.drop (fromIntegral (at - loaderBase)) stock)
        held = foldl (\bytes v -> let at = veneerAddress (admittedVeneer v) in put base (Extent at (offsetBy 4 at)) (sourceWord at) bytes)
          loader [v | v <- admittedBankVeneers admitted, veneerDomain (admittedVeneer v) == domain]
    pure (domain, held)
  let loaders = M.fromList owned
      bankRows =
        [ BankEntryRow at (U.word32At stock offset) (veneerWord (admittedVeneer v))
        | v <- admittedBankVeneers admitted
        , let domain = veneerDomain (admittedVeneer v)
              at@(GuestAddress address) = veneerAddress (admittedVeneer v)
              GuestAddress loaderBase = mapBase (domainMap union domain)
              stock = sourceLoaders source M.! domain
              offset = fromIntegral (address - loaderBase)
        ]
  patches <- fmap concat $ forM domains $ \domain -> do
    let dm = domainMap union domain
        current = sourceLoaders source M.! domain
        target = loaders M.! domain
    either (Left . PatchRejected) Right $
      sequence
        [ F.loaderWordPatch (F.LoaderId (domainLoaderId domain)) (start + fromIntegral off) (U.word32At current at) (U.word32At target at)
        | c <- mapCarriers dm
        , let extent@(Extent (GuestAddress start) _) = carrierExtent c
        , let GuestAddress loaderBase = mapBase dm
        , off <- [0, 4 .. extentBytes extent - 4]
        , let at = fromIntegral (start - loaderBase) + off
        , U.word32At current at /= U.word32At target at
        ]
  dat <- rebuild (sourceParsed source) patches
  confineChanges admitted dat
  consumed <- either (const (Left ContainerRejected)) Right (U.parseContainer dat)
  forM_ domains $ \domain -> do
    loader <- containedLoader (U.parsedParts consumed) domain
    require (loader == loaders M.! domain) (StagedLoaderMismatch domain)
  restored <- restore admitted dat
  require (restored == sourceDat source) RestoreMismatch
  pure (Staged admitted dat loaders bankRows)
  where
    offsetBy n (GuestAddress value) = GuestAddress (value + n)

rebuild :: U.Parsed -> [F.LoaderWordPatch] -> Either StageError B.ByteString
rebuild parsed patches = do
  let step = either (const (Left ContainerRejected)) Right
  parts <- step (F.applyLoaderWordPatches patches (U.parsedParts parsed))
  bytes <- step (U.rebuildContainer parsed parts)
  consumed <- step (U.parseContainer bytes)
  step (F.verifyPreTablePatches [] patches parsed consumed)
  pure bytes

restore :: Admitted -> B.ByteString -> Either StageError B.ByteString
restore admitted dat = do
  parsed <- either (const (Left ContainerRejected)) Right (U.parseContainer dat)
  patches <- fmap concat $ forM domains $ \domain -> do
    current <- containedLoader (U.parsedParts parsed) domain
    let dm = domainMap (admittedUnion admitted) domain
        stock = sourceLoaders (admittedSource admitted) M.! domain
    either (Left . PatchRejected) Right $
      sequence
        [ F.loaderWordPatch (F.LoaderId (domainLoaderId domain)) (start + fromIntegral off) (U.word32At current at) (U.word32At stock at)
        | c <- mapCarriers dm
        , let extent@(Extent (GuestAddress start) _) = carrierExtent c
        , let GuestAddress loaderBase = mapBase dm
        , off <- [0, 4 .. extentBytes extent - 4]
        , let at = fromIntegral (start - loaderBase) + off
        , U.word32At current at /= U.word32At stock at
        ]
  rebuild parsed patches

confineChanges :: Admitted -> B.ByteString -> Either StageError ()
confineChanges admitted dat = do
  let source = admittedSource admitted
      original = sourceDat source
      parsed = sourceParsed source
      mainStart = U.stagingLength + fromIntegral (U.hMainOffset (U.parsedHeader parsed))
  ranges <- fmap concat $ forM domains $ \domain -> do
    segment <- segmentOf (U.parsedParts parsed) domain
    pure
      [ (mainStart + fromIntegral (U.segFlash segment) + fromIntegral (start - U.segLoad segment), extentBytes extent)
      | c <- mapCarriers (domainMap (admittedUnion admitted) domain)
      , let extent@(Extent (GuestAddress start) _) = carrierExtent c
      ]
  require (B.length dat == B.length original) (ChangeOutside (min (B.length dat) (B.length original)))
  let allowed = (U.mainChecksumOffset, 4) : ranges
  forM_ (find (\i -> not (any (\(lo, len) -> i >= lo && i < lo + len) allowed)) [i | (i, True) <- zip [0 ..] (B.zipWith (/=) original dat)]) (Left . ChangeOutside)

stagedLoader :: Staged -> Domain -> B.ByteString
stagedLoader staged domain = stagedLoaders staged M.! domain

contractValue :: Staged -> Value
contractValue staged = object
  [ "schema" .= (1 :: Int)
  , "piece_kind" .= ("rtos-platform" :: String)
  , "candidate_dat_sha256" .= sha (stagedDat staged)
  , "loaders" .=
      [ object
          [ "domain" .= domainLabel domain
          , "stock_sha256" .= sha (sourceLoaders source M.! domain)
          , "staged_sha256" .= sha (stagedLoader staged domain)
          , "carriers" .= [object ["group" .= groupLabel (carrierGroup c), "start" .= addressText (extentStart (carrierExtent c)), "end" .= addressText (extentEnd (carrierExtent c))] | c <- mapCarriers (domainMap union domain)]
          ]
      | domain <- domains
      ]
  , "bank_entries" .=
      [ object
          [ "domain" .= domainLabel (veneerDomain (admittedVeneer v))
          , "name" .= entryName (admittedEntry v)
          , "address" .= addressText (veneerAddress (admittedVeneer v))
          , "symbol" .= entrySymbol (admittedEntry v)
          , "target" .= addressText (GuestAddress (admittedTarget v))
          ]
      | v <- admittedBankVeneers admitted
      ]
  , "entries" .=
      [ object
          [ "group" .= groupLabel (entryGroup e)
          , "name" .= entryName e
          , "address" .= addressText (entryAddress e)
          , "symbol" .= entrySymbol e
          , "veneer" .= entryVeneer e
          ]
      | domain <- domains, e <- mapEntries (domainMap union domain)
      ]
  , "frame_premises" .=
      [ object ["domain" .= domainLabel domain, "premise" .= premise]
      | domain <- domains, premise <- domainFramePremises (admittedDomains admitted M.! domain)
      ]
  , "entry_frame_results" .=
      [ entryFrameValue domain entry
      | domain <- domains
      , entry <- mapEntries (domainMap union domain)
      , entryGroup entry `elem` [TaskRecords, Cyclic, Timer]
      ]
  ]
  where
    admitted = stagedAdmitted staged
    source = admittedSource admitted
    union = admittedUnion admitted
    addressText (GuestAddress value) = hexText value
    entryFrameValue domain entry = object
      [ "domain" .= domainLabel domain
      , "group" .= groupLabel (entryGroup entry)
      , "name" .= entryName entry
      , "symbol" .= entrySymbol entry
      , "result" .= result
      ]
      where
        dm = domainMap union domain
        symbols = domainSymbols (admittedDomains admitted M.! domain)
        roots = [GuestAddress (F.symbolAddress symbol) | symbol <- symbols, F.symbolName symbol == entrySymbol entry]
        external = S.fromList [address | declared <- mapExternals dm, let GuestAddress address = externalAddress declared]
        code = OwnedCode (mapBase dm) (stagedLoader staged domain) (map carrierExtent (mapCarriers dm))
        result = case roots of
          [root] -> case framesWith external code [root] of
            Left err -> object ["status" .= ("premise" :: String), "premise" .= show err]
            Right (walked, edges) -> object
              [ "status" .= (if null edges then "closed-owned-paths" else "retained-frame-premises" :: String)
              , "owned_frames" .= M.size walked
              , "frames" .= map show (M.elems walked)
              , "external_edges" .= map show edges
              ]
          _ -> object ["status" .= ("missing-or-ambiguous-root" :: String)]
