{-# LANGUAGE OverloadedStrings #-}

-- | The declared retired-carrier union and its emitted demand.
module Replacement.RtosPlatform.Union
  ( Group (..)
  , groupLabel
  , Entry (..)
  , Carrier (..)
  , External (..)
  , ExternalKind (..)
  , Demand (..)
  , DomainMap (..)
  , Union (..)
  , UnionError (..)
  , FitError (..)
  , parseUnion
  , RootStockSource (..)
  , rootStockSource
  , domainMap
  , groupedRuns
  , activeEntries
  , EntryTarget (..)
  , branchTarget
  , resolveEntryTarget
  , runs
  , fit
  , totalRunBytes
  , totalDemandBytes
  ) where

import Control.Monad (forM, forM_, unless, when)
import Data.Aeson (FromJSON (..), withObject, withText, (.:), (.:?), (.!=))
import qualified Data.Aeson as J
import qualified Data.Aeson.Key as Key
import qualified Data.Aeson.KeyMap as KeyMap
import Data.Aeson.Types (Parser)
import Data.Bits ((.&.), (.|.), shiftL, shiftR)
import qualified Data.ByteString as B
import qualified Data.Text as T
import Data.Int (Int32)
import Data.List (sortOn)
import Data.Word (Word32)
import Numeric (readHex)
import Replacement.RtosOwnFirst.Regions (Domain (..), Extent (..), GuestAddress (..), domains, extentBytes, extentContains)
import qualified Replacement.RtosPlatform.Aggregate as A

data Group = OwnFirst | S1 | S2 | S3a | S3b | S3c | S3d | Semaphore | FixedPool | TaskRecords | DataQueue | GlobalLock | Cyclic | Timer | IrqCache | KernelStartup | KernelEarly | EventFlag | Shared
  deriving (Eq, Ord, Show, Enum, Bounded)

groupLabel :: Group -> String
groupLabel value = case value of
  OwnFirst -> "own-first"
  S1 -> "s1"
  S2 -> "s2"
  S3a -> "s3a"
  S3b -> "s3b"
  S3c -> "s3c"
  S3d -> "s3d"
  Semaphore -> "semaphore"
  FixedPool -> "fixed-pool"
  TaskRecords -> "task-records"
  DataQueue -> "data-queue"
  GlobalLock -> "global-lock"
  Cyclic -> "cyclic"
  Timer -> "timer"
  IrqCache -> "irq-cache"
  KernelStartup -> "kernel-startup"
  KernelEarly -> "kernel-early"
  EventFlag -> "event-flag"
  Shared -> "shared"

data Entry = Entry
  { entryGroup :: Group
  , entryName :: String
  , entryAddress :: GuestAddress
  , entrySymbol :: String
  , entrySection :: String
  , entryVeneer :: String
  , entryPinned :: Bool
  , entryBody :: A.EntryBody
  }
  deriving (Eq, Show)

data Carrier = Carrier {carrierGroup :: Group, carrierExtent :: Extent} deriving (Eq, Show)

data ExternalKind = OwnedEntry | RetainedService | ScratchEntry deriving (Eq, Show)

data External = External {externalName :: String, externalAddress :: GuestAddress, externalKind :: ExternalKind}
  deriving (Eq, Show)

data Demand = Demand {demandGroup :: Group, demandSymbol :: String, demandBytes :: Int} deriving (Eq, Show)

data DomainMap = DomainMap
  { mapDomain :: Domain
  , mapBase :: GuestAddress
  , mapSize :: Int
  , mapEntries :: [Entry]
  , mapCarriers :: [Carrier]
  , mapExternals :: [External]
  , mapDemand :: [Demand]
  , mapStockWords :: [GuestAddress]
  , mapPrunedEntries :: [GuestAddress]
  -- | Loader words the landed Root staged image holds at their stock values.
  , mapRootStock :: [Extent]
  }
  deriving (Eq, Show)

data Union = Union
  { unionFill :: Word32
  , unionA :: DomainMap
  , unionB :: DomainMap
  , unionReserved :: [(Group, [String])]
  }
  deriving (Eq, Show)

data UnionError
  = UnionUnparsed String
  | FillWordDiffers Word32
  | DomainBaseDiffers Domain GuestAddress
  | CarrierNotAligned Domain Extent
  | CarriersOverlap Domain Extent Extent
  | EntryOutsideCarrier Domain Entry
  | EntryRepeated Domain GuestAddress
  | ExternalOutsideLoader Domain External
  | RetainedInsideCarrier Domain External
  | OwnedOutsideEntries Domain External
  | BankEntryPinned Domain Entry
  | BankSymbolShared Entry
  | StockWordOutsideLoader Domain GuestAddress
  | StockWordInCarrier Domain GuestAddress Extent
  | PrunedEntryInvalid Domain GuestAddress
  | RootStockInvalid Domain Extent
  | RootStockMissing Domain
  | RootStockUnbound (Maybe RootStockSource)
  deriving (Eq, Show)

data FitError
  = CarrierDeficit Domain Group String Int Int
  | TotalDeficit Domain Int Int
  deriving (Eq, Show)

hexWord :: J.Value -> Parser Word32
hexWord = withText "hex word" $ \text -> case T.unpack text of
  '0' : 'x' : digits@(_ : _) | all (`elem` ("0123456789abcdef" :: String)) digits -> case readHex digits of
    [(value, "")] | value <= toInteger (maxBound :: Word32) -> pure (fromInteger value)
    _ -> fail ("not a 32-bit word: " ++ T.unpack text)
  _ -> fail ("not a lowercase 0x hex word: " ++ T.unpack text)

address :: J.Object -> J.Key -> Parser GuestAddress
address object key = object .: key >>= fmap GuestAddress . hexWord

group :: J.Value -> Parser Group
group = withText "group" $ \text -> case [g | g <- [minBound .. maxBound], groupLabel g == T.unpack text] of
  [g] -> pure g
  _ -> fail "unknown group"

newtype ParsedEntry = ParsedEntry Entry
instance FromJSON ParsedEntry where
  parseJSON = withObject "entry" $ \o ->
    fmap ParsedEntry $
      Entry <$> (o .: "group" >>= group)
        <*> o .: "name"
        <*> address o "address"
        <*> o .: "symbol"
        <*> o .: "section"
        <*> o .: "veneer"
        <*> (o .:? "pinned" .!= False)
        <*> (o .:? "body" >>= body)
    where
      body value = case value :: Maybe String of
        Nothing -> pure A.LoaderBody
        Just "bank" -> pure A.BankBody
        Just other -> fail ("unknown entry body: " ++ other)

newtype ParsedCarrier = ParsedCarrier Carrier
instance FromJSON ParsedCarrier where
  parseJSON = withObject "carrier" $ \o ->
    fmap ParsedCarrier $ Carrier <$> (o .: "group" >>= group) <*> (Extent <$> address o "start" <*> address o "end")

newtype ParsedExternal = ParsedExternal External
instance FromJSON ParsedExternal where
  parseJSON = withObject "external" $ \o -> do
    kind <- o .: "kind"
    externalKind <- case kind :: String of
      "owned" -> pure OwnedEntry
      "retained" -> pure RetainedService
      "scratch" -> pure ScratchEntry
      _ -> fail "unknown external kind"
    fmap ParsedExternal $ External <$> o .: "name" <*> address o "address" <*> pure externalKind

newtype ParsedDemand = ParsedDemand Demand
instance FromJSON ParsedDemand where
  parseJSON = withObject "demand" $ \o -> do
    bytes <- o .: "bytes"
    unless (bytes > 0) (fail "non-positive demand")
    fmap ParsedDemand $ Demand <$> (o .: "group" >>= group) <*> o .: "symbol" <*> pure bytes

newtype ParsedDomain = ParsedDomain DomainMap
instance FromJSON ParsedDomain where
  parseJSON = withObject "domain" $ \o -> do
    base <- address o "loader_base"
    size <- o .: "loader_size"
    entries <- o .: "entries"
    carriers <- o .: "carriers"
    externals <- o .: "externals"
    demand <- o .: "demand"
    stockWords <- traverse (fmap GuestAddress . hexWord) =<< (o .:? "stock_words" .!= [])
    pruned <- traverse (fmap GuestAddress . hexWord) =<< (o .:? "pruned_entries" .!= [])
    rootStock <- traverse extent =<< (o .:? "root_stock" .!= [])
    pure (ParsedDomain (DomainMap (if base == GuestAddress 0x40000 then DomainA else DomainB) base size [e | ParsedEntry e <- entries] [c | ParsedCarrier c <- carriers] [e | ParsedExternal e <- externals] [d | ParsedDemand d <- demand] stockWords pruned rootStock))
    where
      extent = withObject "root stock run" $ \run -> Extent <$> address run "start" <*> address run "end"

instance FromJSON Union where
  parseJSON = withObject "union" $ \o -> do
    fill <- o .: "fill_word" >>= hexWord
    ds <- o .: "domains"
    ParsedDomain a <- ds .: "a"
    ParsedDomain b <- ds .: "b"
    reserved <- o .:? "reserved_prefixes" .!= KeyMap.empty
    reservedGroups <- forM (KeyMap.toList reserved) $ \(key, value) -> do
      parsed <- group (J.String (Key.toText key))
      names <- parseJSON value
      pure (parsed, names)
    pure (Union fill a b reservedGroups)

-- | SHA-256 of the landed Root candidate DAT and of its A and B loaders, the image every
-- @root_stock@ run is read from.
rootStockSource :: RootStockSource
rootStockSource = RootStockSource
  "09f14a633dee49ed266855dee62806d6cacf4898d565c5d58af70858c417e300"
  "90f8da59257b3e6e7965aa881914bac9347091d93c06fc4fc5ae9b9de5cbfb62"
  "a3c578e44643a84e3ffe493e9fb15b643cb9ebcd92a788e5fc8f93a194af58aa"

data RootStockSource = RootStockSource
  { rootDatSha256 :: String
  , rootLoaderASha256 :: String
  , rootLoaderBSha256 :: String
  }
  deriving (Eq, Show)

newtype ParsedRootSource = ParsedRootSource (Maybe RootStockSource)
instance FromJSON ParsedRootSource where
  parseJSON = withObject "carriers" $ \o -> do
    source <- o .:? "root_stock_source"
    ParsedRootSource <$> traverse (withObject "root stock source" $ \s ->
      RootStockSource <$> s .: "dat_sha256" <*> s .: "loader_a_sha256" <*> s .: "loader_b_sha256") source

parseUnion :: B.ByteString -> Either UnionError Union
parseUnion bytes = do
  union <- either (Left . UnionUnparsed) Right (J.eitherDecodeStrict bytes)
  ParsedRootSource source <- either (Left . UnionUnparsed) Right (J.eitherDecodeStrict bytes)
  unless (unionFill union == 0xe7f000f0) (Left (FillWordDiffers (unionFill union)))
  when (any (not . null . mapRootStock . domainMap union) domains && source /= Just rootStockSource)
    (Left (RootStockUnbound source))
  forM_ domains $ \domain -> do
    let dm = domainMap union domain
        expected = GuestAddress (if domain == DomainA then 0x40000 else 0xd0000)
    unless (mapBase dm == expected) (Left (DomainBaseDiffers domain (mapBase dm)))
    forM_ (mapCarriers dm) $ \c -> do
      let e@(Extent (GuestAddress lo) (GuestAddress hi)) = carrierExtent c
      unless (lo `mod` 4 == 0 && hi `mod` 4 == 0 && lo < hi) (Left (CarrierNotAligned domain e))
      let GuestAddress base = mapBase dm
      unless (lo >= base && hi <= base + fromIntegral (mapSize dm)) (Left (CarrierNotAligned domain e))
    forM_ (mapStockWords dm) $ \at@(GuestAddress word) -> do
      let GuestAddress base = mapBase dm
      unless (word `mod` 4 == 0 && word >= base && word < base + fromIntegral (mapSize dm))
        (Left (StockWordOutsideLoader domain at))
      forM_ [extent | carrier <- mapCarriers dm, let extent = carrierExtent carrier, extentContains extent at] $
        Left . StockWordInCarrier domain at
    forM_ (zip (sortOn (extentStart . carrierExtent) (mapCarriers dm)) (drop 1 (sortOn (extentStart . carrierExtent) (mapCarriers dm)))) $ \(left, right) ->
      when (extentEnd (carrierExtent left) > extentStart (carrierExtent right)) (Left (CarriersOverlap domain (carrierExtent left) (carrierExtent right)))
    forM_ (mapEntries dm) $ \e ->
      unless (any (\c -> extentContains (carrierExtent c) (entryAddress e)) (mapCarriers dm)
              || (entryAddress e `elem` mapStockWords dm && entryAddress e `elem` mapPrunedEntries dm))
        (Left (EntryOutsideCarrier domain e))
    forM_ (zip (sortOn entryAddress (mapEntries dm)) (drop 1 (sortOn entryAddress (mapEntries dm)))) $ \(left, right) ->
      when (entryAddress left == entryAddress right) (Left (EntryRepeated domain (entryAddress left)))
    forM_ (mapPrunedEntries dm) $ \at ->
      unless (any (\e -> entryAddress e == at && entryBody e == A.LoaderBody && not (entryPinned e)) (mapEntries dm))
        (Left (PrunedEntryInvalid domain at))
    let GuestAddress loaderBase = mapBase dm
        rootRuns = mapRootStock dm
    forM_ rootRuns $ \e@(Extent (GuestAddress lo) (GuestAddress hi)) ->
      unless (lo `mod` 4 == 0 && hi `mod` 4 == 0 && lo < hi && lo >= loaderBase && hi <= loaderBase + fromIntegral (mapSize dm))
        (Left (RootStockInvalid domain e))
    forM_ (zip rootRuns (drop 1 rootRuns)) $ \(left, right) ->
      unless (extentEnd left < extentStart right) (Left (RootStockInvalid domain right))
    when (not (null (mapPrunedEntries dm)) && null rootRuns) (Left (RootStockMissing domain))
    forM_ [e | e <- mapEntries dm, entryBody e == A.BankBody, entryPinned e] $ \e ->
      Left (BankEntryPinned domain e)
    forM_ (mapExternals dm) $ \e -> case externalKind e of
      ScratchEntry -> pure ()
      _ -> do
        let GuestAddress at = externalAddress e
            GuestAddress base = mapBase dm
        unless (at >= base && at < base + fromIntegral (mapSize dm)) (Left (ExternalOutsideLoader domain e))
        case externalKind e of
          RetainedService ->
            when (any (\c -> extentContains (carrierExtent c) (externalAddress e)) (mapCarriers dm))
              (Left (RetainedInsideCarrier domain e))
          OwnedEntry ->
            unless (any (\entry -> entryAddress entry == externalAddress e) (mapEntries dm))
              (Left (OwnedOutsideEntries domain e))
  let bankSymbols domain = [entrySymbol e | e <- mapEntries (domainMap union domain), entryBody e == A.BankBody]
  forM_ [e | e <- mapEntries (unionA union), entryBody e == A.BankBody, entrySymbol e `elem` bankSymbols DomainB] $ \e ->
    Left (BankSymbolShared e)
  pure union

domainMap :: Union -> Domain -> DomainMap
domainMap union domain = case domain of
  DomainA -> unionA union
  DomainB -> unionB union

activeEntries :: DomainMap -> [Entry]
activeEntries dm = filter (\e -> entryAddress e `notElem` mapPrunedEntries dm) (mapEntries dm)

-- | The carrier bytes between entry words, in address order, tagged with the
-- group of the carrier that produced them.
groupedRuns :: DomainMap -> [(Group, Extent)]
groupedRuns dm = concatMap split (if pooled then merge ordered else ordered)
  where
    pooled = not (null (mapPrunedEntries dm))
    ordered = sortOn (extentStart . carrierExtent) (mapCarriers dm)
    merge (Carrier _ (Extent a b) : Carrier _ (Extent c d) : rest) | b == c =
      merge (Carrier Shared (Extent a d) : rest)
    merge (Carrier _ e : rest) = Carrier Shared e : merge rest
    merge [] = []
    addresses = sortOn id (map entryAddress (activeEntries dm))
    split carrier = [(carrierGroup carrier, Extent a b) | (a, b) <- zip starts ends, b > a]
      where
        Extent start end = carrierExtent carrier
        inside = [p | p <- addresses, start <= p, p < end]
        starts = start : map (offset 4) inside
        ends = inside ++ [end]
        offset n (GuestAddress p) = GuestAddress (p + n)

-- | The carrier bytes between entry words, in address order.
runs :: DomainMap -> [Extent]
runs = map snd . groupedRuns

totalRunBytes :: DomainMap -> Int
totalRunBytes = sum . map extentBytes . runs

totalDemandBytes :: DomainMap -> Int
totalDemandBytes = sum . map demandBytes . mapDemand

-- | First-fit decreasing over whole sections. A section that exceeds the
-- largest entry-free run cannot be placed without slicing it.
fit :: DomainMap -> Either FitError ()
fit dm = do
  let largest = maximum (0 : map extentBytes (runs dm))
  forM_ (sortOn (negate . demandBytes) (mapDemand dm)) $ \d ->
    when (demandBytes d > largest) (Left (CarrierDeficit (domainOf dm) (demandGroup d) (demandSymbol d) (demandBytes d) largest))
  let demand = totalDemandBytes dm
      supply = totalRunBytes dm
  when (demand > supply) (Left (TotalDeficit (domainOf dm) demand supply))
  where
    domainOf = mapDomain

-- | Where an entry veneer leads: a body in the linked aggregate, or the fixed-bank address
-- of a bank-bodied entry, which only the joint bank admission accepts.
data EntryTarget = LinkedTarget A.AggregateSymbol | BankTarget GuestAddress
  deriving (Eq, Show)

-- | The destination of an unconditional A32 @b@ at @source@.
branchTarget :: Word32 -> Word32 -> Maybe Word32
branchTarget source word
  | word .&. 0xff000000 == 0xea000000 =
      let offset = (fromIntegral ((word .&. 0xffffff) `shiftL` 8) :: Int32) `shiftR` 6
       in Just (source + 8 + fromIntegral offset)
  | otherwise = Nothing

resolveEntryTarget :: A.AggregateImage -> [A.AggregateSymbol] -> [A.SectionPlacement] -> Entry -> Either String EntryTarget
resolveEntryTarget image symbols placements entry = do
  let GuestAddress veneerAddress = entryAddress entry
  case named (entryVeneer entry) of
    [veneer] | A.symbolAddress veneer == veneerAddress, A.symbolSize veneer == 4 -> Right ()
    _ -> Left ("missing exact fixed entry veneer: " ++ entryVeneer entry)
  instruction <- wordAt veneerAddress
  case entryBody entry of
    A.BankBody -> case branchTarget veneerAddress instruction of
      Just target | not (insideImage target) -> Right (BankTarget (GuestAddress target))
      _ -> Left ("bank entry veneer does not leave the aggregate: " ++ entryVeneer entry)
    A.LoaderBody -> do
      target <- case named (entrySymbol entry) of
        [symbol] -> Right symbol
        [] -> do
          thunk <- case [placement | placement <- placements,
            A.placementSection placement == entrySection entry,
            A.placementBytes placement == 4] of
            [placement] -> Right placement
            _ -> Left ("missing allocated entry thunk: " ++ entrySymbol entry)
          body <- case named (entrySymbol entry ++ "_body") of
            [symbol] -> Right symbol
            _ -> Left ("missing positive-size entry body: " ++ entrySymbol entry)
          let thunkAddress = A.placementAddress thunk
          thunkWord <- wordAt thunkAddress
          unless (branchTarget thunkAddress thunkWord == Just (A.symbolAddress body))
            (Left ("allocated entry thunk does not branch to its body: " ++ entrySymbol entry))
          pure (A.AggregateSymbol (entrySymbol entry) thunkAddress 4)
        _ -> Left ("duplicate entry symbol: " ++ entrySymbol entry)
      unless (branchTarget veneerAddress instruction == Just (A.symbolAddress target))
        (Left ("fixed entry veneer does not branch to its target: " ++ entryVeneer entry))
      pure (LinkedTarget target)
  where
    named name = [symbol | symbol <- symbols, A.symbolName symbol == name, A.symbolSize symbol > 0]
    insideImage at = A.imageBase image <= at
      && toInteger at < toInteger (A.imageBase image) + toInteger (B.length (A.imageBytes image))
    wordAt location = do
      bytes <- A.sliceAggregate image location 4
      pure (B.foldr (\byte value -> fromIntegral byte .|. (value `shiftL` 8)) (0 :: Word32) bytes)
