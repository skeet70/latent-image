{-# LANGUAGE OverloadedStrings #-}

-- | Reading a linked aggregate image and installing its relocated symbols over a stock base.
module Replacement.RtosPlatform.Aggregate
  ( AggregateImage (..)
  , AggregateSymbol (..)
  , SectionPlacement (..)
  , parseAggregateSymbols
  , parsePlacements
  , placementExecutable
  , CarrierUnion (..)
  , CarrierEntry (..)
  , EntryBody (..)
  , parseCarrierUnion
  , BankImage (..)
  , parseBankImage
  , stagedBank
  , StagedSide (..)
  , stagedSideA
  , stagedSideB
  , stagedSide
  , stagedHelpers
  , domainBPages
  , branchedBody
  , installPlacements
  , aggregateImage
  , symbolsWithPrefixes
  , sliceAggregate
  , installAggregate
  , installSymbol
  , carrierBytes
  , installCarriers
  ) where

import Control.Monad (foldM)
import Data.Aeson (FromJSON (..), eitherDecodeStrict', withObject, (.:), (.:?), (.!=))
import Data.Bits (shiftR, (.&.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.Text as T
import Data.List (isPrefixOf, sortOn, stripPrefix)
import Data.Maybe (catMaybes)
import qualified Data.Set as S
import Data.Word (Word32)
import Numeric (readHex)

data AggregateSymbol = AggregateSymbol
  { symbolName :: String
  , symbolAddress :: Word32
  , symbolSize :: Word32
  }
  deriving (Eq, Show)

-- | The flat image from its lowest linked symbol.
data AggregateImage = AggregateImage
  { imageBase :: Word32
  , imageBytes :: B.ByteString
  }
  deriving (Eq, Show)

data SectionPlacement = SectionPlacement
  { placementAddress :: Word32
  , placementBytes :: Word32
  , placementSection :: String
  }
  deriving (Eq, Show)

placementExecutable :: SectionPlacement -> Bool
placementExecutable placement = any isSection [".text", ".kernel_owned.text"]
  where
    name = placementSection placement
    isSection prefix = prefix == name || (prefix ++ ".") `isPrefixOf` name

instance FromJSON SectionPlacement where
  parseJSON = withObject "placement" $ \o ->
    SectionPlacement
      <$> (o .: "address" >>= either fail pure . hexPlacement)
      <*> o .: "bytes"
      <*> o .: "section"

newtype ParsedPlacements = ParsedPlacements [SectionPlacement]
instance FromJSON ParsedPlacements where
  parseJSON = withObject "placements" $ \o -> ParsedPlacements <$> o .: "placements"

parsePlacements :: B.ByteString -> Either String [SectionPlacement]
parsePlacements bytes = do
  ParsedPlacements placements <- eitherDecodeStrict' bytes
  pure placements

-- | Where an entry's body is linked: in its domain's loader carriers, or in the fixed bank
-- behind a four-byte veneer at the entry.
data EntryBody = LoaderBody | BankBody
  deriving (Eq, Show)

data CarrierEntry = CarrierEntry
  { carrierEntryAddress :: Word32
  , carrierEntrySymbol :: String
  , carrierEntryBody :: EntryBody
  }
  deriving (Eq, Show)

-- | The fill word, the carrier extents and the entries of both domains, from the declared
-- carrier union. A staged loader is the stock loader with each carrier extent replaced by the
-- aggregate image's bytes where a symbol or placement covers them and by the fill word elsewhere.
data CarrierUnion = CarrierUnion
  { carrierFill :: Word32
  , carrierExtentsA :: [(Word32, Word32)]
  , carrierExtentsB :: [(Word32, Word32)]
  , carrierEntriesA :: [CarrierEntry]
  , carrierEntriesB :: [CarrierEntry]
  }
  deriving (Eq, Show)

newtype ParsedCarrierUnion = ParsedCarrierUnion CarrierUnion

instance FromJSON ParsedCarrierUnion where
  parseJSON = withObject "carrier union" $ \o -> do
    fill <- o .: "fill_word" >>= either fail pure . hexPlacement
    domains <- o .: "domains"
    a <- domainOf domains "a"
    b <- domainOf domains "b"
    pure (ParsedCarrierUnion (CarrierUnion fill (fst a) (fst b) (snd a) (snd b)))
    where
      domainOf value label =
        withObject "domains" (\domains -> domains .: label >>= withObject "domain" (\one -> do
          extents <- one .: "carriers" >>= mapM carrier
          pruned <- S.fromList <$> (one .:? "pruned_entries" .!= [] >>= mapM (either fail pure . hexPlacement))
          entries <- one .: "entries" >>= mapM entry
          pure (extents, filter (\slot -> S.notMember (carrierEntryAddress slot) pruned) entries))) value
      carrier = withObject "carrier" $ \c ->
        (,) <$> (c .: "start" >>= either fail pure . hexPlacement)
            <*> (c .: "end" >>= either fail pure . hexPlacement)
      entry = withObject "entry" $ \e ->
        CarrierEntry
          <$> (e .: "address" >>= either fail pure . hexPlacement)
          <*> e .: "symbol"
          <*> (e .:? "body" >>= entryBody)
      entryBody body = case body :: Maybe T.Text of
        Nothing -> pure LoaderBody
        Just "bank" -> pure BankBody
        Just other -> fail ("unknown entry body: " ++ T.unpack other)

parseCarrierUnion :: B.ByteString -> Either String CarrierUnion
parseCarrierUnion bytes = do
  ParsedCarrierUnion union <- eitherDecodeStrict' bytes
  pure union

-- | The fixed bank body at the address its final link names with @__fixed_body_start@.
data BankImage = BankImage
  { bankBase :: Word32
  , bankBytes :: B.ByteString
  }
  deriving (Eq, Show)

-- | Binds a fixed body binary to the @llvm-nm -S --defined-only@ rows of the link that produced it.
parseBankImage :: B.ByteString -> B.ByteString -> Either String BankImage
parseBankImage symbols body = do
  start <- boundary "__fixed_body_start"
  end <- boundary "__fixed_body_end"
  if toInteger end - toInteger start /= toInteger (B.length body) || B.null body
    then Left ("fixed body spans " ++ show (B.length body) ++ " bytes, its symbols span " ++ show (toInteger end - toInteger start))
    else Right (BankImage start body)
  where
    boundary :: String -> Either String Word32
    boundary name = case [address | row <- C.lines symbols, (addressText : rest) <- [C.words row], lastName rest == Just name, [(address, "")] <- [readHex (C.unpack addressText)]] of
      [address] | address <= toInteger (maxBound :: Word32) -> Right (fromInteger address)
      _ -> Left ("fixed body symbols lack exactly one " ++ name)
    lastName rest = case reverse rest of
      (name : _) -> Just (C.unpack name)
      [] -> Nothing

-- | The bank body a staged slice's link bounds with its one @__<name>_bank_start@ / @__<name>_bank_end@ pair of
-- @llvm-nm -S@ rows, cut from the FFBOOT, whose offsets are load addresses. A domain B harness link bounds its body
-- with @_harness_start@ and @_harness_end@.
stagedBank :: B.ByteString -> B.ByteString -> Either String BankImage
stagedBank ffboot symbols =
  case [ (low, high) | kind <- ["_bank", "_harness"]
       , (start, low) <- named, Just stem <- [reverse <$> stripPrefix (reverse (kind ++ "_start")) (reverse start)]
       , (end, high) <- named, end == stem ++ kind ++ "_end", low < high ] of
    [(low, high)] | fromIntegral high <= B.length ffboot ->
      Right (BankImage low (B.take (fromIntegral (high - low)) (B.drop (fromIntegral low) ffboot)))
    _ -> Left "the staged symbols do not bound one bank body inside the FFBOOT"
  where
    named = [ (C.unpack name, fromInteger address :: Word32) | row <- C.lines symbols, [a, _, _, name] <- [C.words row]
            , [(address, "")] <- [readHex (C.unpack a)], address <= toInteger (maxBound :: Word32) ]

-- | The loader a staged run boots as the owned role: its load address and size, the end of its code below the count words, and
-- K5's five entry stubs and the runs they retire.
data StagedSide = StagedSide
  { sideLoader :: Word32
  , sideLoaderBytes :: Word32
  , sideCodeEnd :: Word32
  , sideHelperEntries :: [Word32]
  , sideHelperRuns :: [(Word32, Word32)]
  }
  deriving (Eq, Show)

stagedSideA, stagedSideB :: StagedSide
stagedSideA = StagedSide 0x40000 0xdae0 0x4da80 [0x444e4, 0x44568, 0x44744, 0x44800, 0x448e4] [(0x444e4, 0x150), (0x44744, 0x27c)]
stagedSideB = StagedSide 0xd0000 0xdaa0 0xdda40 [0xd44a4, 0xd4528, 0xd4704, 0xd47c0, 0xd48a4] [(0xd44a4, 0x150), (0xd4704, 0x27c)]

-- | @--staged-domain a|b@, loader A when absent.
stagedSide :: [String] -> Either String StagedSide
stagedSide arguments = case [value | (flag, value) <- zip arguments (drop 1 arguments), flag == "--staged-domain"] of
  [] -> Right stagedSideA
  ["a"] -> Right stagedSideA
  ["b"] -> Right stagedSideB
  _ -> Left "--staged-domain takes a or b, once"

-- | K5's entry stubs and bank body, named by its link's @llvm-nm -S@ rows.
stagedHelpers :: StagedSide -> B.ByteString -> B.ByteString -> Either String ([(Word32, Word32)], BankImage)
stagedHelpers side ffboot symbols = do
  body <- stagedBank ffboot symbols
  let stubs = [ (address, size) | row <- C.lines symbols, [a, s, _, _] <- [C.words row]
              , [(address, "")] <- [readHex (C.unpack a)], [(size, "")] <- [readHex (C.unpack s)], size > 0, address < 0xb00000 ]
  if sortOn id (map fst stubs) == sideHelperEntries side && all ((== 16) . snd) stubs
    then Right (stubs, body)
    else Left "the K5 symbols do not name five 16-byte entry stubs at the helper entries"

-- | Where an entry holding a lone @b@ goes, up to the next trap word, as offsets in the image the entry is given in.
branchedBody :: B.ByteString -> Word32 -> [(Word32, Word32)]
branchedBody bytes entry
  | word entry `shiftR` 24 == 0xea = [(target, until ((== 0xe7f0_00f0) . word) (+ 4) target)]
  | otherwise = []
  where
    word :: Word32 -> Word32
    word at = B.foldr' (\byte acc -> acc * 256 + fromIntegral byte) 0 (B.take 4 (B.drop (fromIntegral at) bytes))
    offset = word entry .&. 0xff_ffff
    target = entry + 8 + 4 * offset - (if offset >= 0x80_0000 then 0x400_0000 else 0)

-- | @xm1_trace_wire::domain_b_harness@'s pages through the uncached alias.
domainBPages :: (Word32, Word32)
domainBPages = (0x40bb0000, 0xa00)

hexPlacement :: T.Text -> Either String Word32
hexPlacement text =
  let raw = T.unpack text
      digits = case raw of
        '0' : 'x' : rest -> rest
        '0' : 'X' : rest -> rest
        _ -> raw
   in case readHex digits of
        [(value, "")] | value <= toInteger (maxBound :: Word32) -> Right (fromInteger value)
        _ -> Left ("placement field is not a 32-bit hex word: " ++ raw)

installPlacements :: Word32 -> B.ByteString -> AggregateImage -> [SectionPlacement] -> Either String B.ByteString
installPlacements base current image = foldM install current
  where
    install bytes placement = do
      section <- sliceAggregate image (placementAddress placement) (placementBytes placement)
      installAt base bytes (placementAddress placement) section

parseAggregateSymbols :: B.ByteString -> Either String [AggregateSymbol]
parseAggregateSymbols bytes = catMaybes <$> mapM parseLine (filter (not . C.null) (C.lines bytes))
  where
    parseLine line = case C.words line of
      [address, size, kind, name] | kind `elem` ["T", "t"] -> do
        start <- hexWord address
        bytes' <- hexWord size
        pure (if bytes' == 0 then Nothing else Just (AggregateSymbol (C.unpack name) start bytes'))
      [_, _, _, _] -> Right Nothing
      _ -> Left ("aggregate symbol row is not ADDR SIZE KIND NAME: " ++ C.unpack line)
    hexWord text = case readHex (C.unpack text) of
      [(value, "")] | value <= toInteger (maxBound :: Word32) -> Right (fromInteger value)
      _ -> Left ("aggregate symbol field is not a 32-bit hex word: " ++ C.unpack text)

-- | The image starts at the lowest symbol address and ends at the highest symbol end.
aggregateImage :: [AggregateSymbol] -> B.ByteString -> Either String AggregateImage
aggregateImage symbols bytes = case sortOn symbolAddress symbols of
  [] -> Left "aggregate image has no code symbols"
  first : rest ->
    let rows = first : rest
        base = symbolAddress first
        top = maximum [symbolAddress row + symbolSize row | row <- rows]
     in if top - base /= fromIntegral (B.length bytes)
          then Left ("aggregate image spans " ++ show (B.length bytes) ++ " bytes, symbols span " ++ show (top - base))
          else Right (AggregateImage base bytes)

symbolsWithPrefixes :: [String] -> [AggregateSymbol] -> [AggregateSymbol]
symbolsWithPrefixes prefixes = filter (\row -> any (`isPrefixOf` symbolName row) prefixes)

sliceAggregate :: AggregateImage -> Word32 -> Word32 -> Either String B.ByteString
sliceAggregate image address size
  | address < imageBase image = Left "aggregate slice starts below its image"
  | toInteger address + toInteger size > toInteger (imageBase image) + toInteger (B.length (imageBytes image)) = Left ("aggregate slice ends above its image: " ++ show (address, size, imageBase image, B.length (imageBytes image)))
  | otherwise =
      Right (B.take (fromIntegral size) (B.drop (fromIntegral (address - imageBase image)) (imageBytes image)))

-- | Writes one symbol's bytes at its linked address inside an image based at @base@.
installSymbol :: Word32 -> B.ByteString -> AggregateImage -> AggregateSymbol -> Either String B.ByteString
installSymbol base current image symbol = do
  bytes <- sliceAggregate image (symbolAddress symbol) (symbolSize symbol)
  installAt base current (symbolAddress symbol) bytes

installAggregate :: Word32 -> B.ByteString -> AggregateImage -> [AggregateSymbol] -> Either String B.ByteString
installAggregate base current image = foldM install current
  where
    install bytes symbol = installSymbol base bytes image symbol

-- | Bytes a staged loader carries for one extent: linked image bytes where a symbol or a
-- placement covers the address, the union fill word elsewhere.
carrierBytes :: Word32 -> [AggregateSymbol] -> [SectionPlacement] -> AggregateImage -> Word32 -> Word32 -> Either String B.ByteString
carrierBytes fill symbols placements image address size
  | size == 0 = Right B.empty
  | otherwise = do
      bytes <- sliceAggregate image address size
      let spans =
            [(symbolAddress s, symbolAddress s + symbolSize s) | s <- symbols, symbolSize s > 0]
              ++ [(placementAddress p, placementAddress p + placementBytes p) | p <- placements, placementBytes p > 0]
          covered at = any (\(lo, hi) -> lo <= at && at < hi) spans
          fillBytes = word32le fill
      pure (B.pack
        [ if covered (address + fromIntegral offset)
            then B.index bytes offset
            else B.index fillBytes (offset `mod` 4)
        | offset <- [0 .. fromIntegral size - 1 :: Int]
        ])

-- | Installs each extent's staged bytes over a base image, leaving bytes outside the
-- extents unchanged.
installCarriers :: Word32 -> B.ByteString -> Word32 -> [AggregateSymbol] -> [SectionPlacement] -> AggregateImage -> [(Word32, Word32)] -> Either String B.ByteString
installCarriers base current fill symbols placements image = foldM install current
  where
    install bytes (address, size) = do
      chunk <- carrierBytes fill symbols placements image address size
      installAt base bytes address chunk

word32le :: Word32 -> B.ByteString
word32le value = B.pack [fromIntegral (value `shiftR` shift) | shift <- [0, 8, 16, 24]]

installAt :: Word32 -> B.ByteString -> Word32 -> B.ByteString -> Either String B.ByteString
installAt base current address bytes
  | address < base = Left "aggregate install starts below the image"
  | toInteger address + toInteger (B.length bytes) > toInteger base + toInteger (B.length current) = Left "aggregate install ends above the image"
  | otherwise =
      let offset = fromIntegral (address - base)
       in Right (B.take offset current <> bytes <> B.drop (offset + B.length bytes) current)
