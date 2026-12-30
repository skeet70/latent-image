-- | The SD-boot RAM image `[0,end of image-5 BSS)` that ROM mode 1 stages from `ffboot.bin` at
-- DRAM 0, route (a0) of `reports/sd-boot-ram-image.md`: the official DAT's first boot record
-- with its NAND loads of loaders A and B, image 4 and the section table skipped, the section
-- table with the preloaded flag `0x61c008` set, and an admitted DAT's components where a NAND
-- boot would load them.
module SdRamImage
  ( OfficialDat, officialFirmware, readOfficialDat, officialDatSha256
  , Component (..), Refusal (..), refusalText, Admitted (..), admitInput
  , MarkerStub, readMarkerStub, Mechanism (..)
  , PatchPurpose (..), Patch (..), Source (..), PlacementName (..), Placement (..), BankRecord (..), bankRecord, SdRamImage (..)
  , composeSdRamImage, renderImage, powerHoldSystemConfig, byteDifferences
  , FailureRoutine, failureRoutine, RecordFailure (..), failurePatches, forcedFailurePatch, addFailureCodes, admitStockRecord, admitReviewedRoutine
  , CodeRange (..), RangeDifference (..), parseFunctionRanges, bankCodeRange, parseWritableSections, codeDifferences
  ) where

import Control.Exception (bracket_)
import Control.Monad (forM, forM_, unless, when)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import Data.Bits (shiftR, (.&.), (.|.))
import Data.List (sortOn)
import Data.Word (Word8, Word32)
import Numeric (readHex)
import BootCard (Config, powerHoldConfig, stockConfig)
import FirmwareComponents
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import RecoveryFirmware
import qualified Replacement.FixedImage.Layout as L
import qualified Replacement.FixedImage.Record as R
import System.Directory (createDirectory, removeDirectoryRecursive)
import System.FilePath ((</>))

officialDatSha256 :: String
officialDatSha256 = "43d67afa1a2bc9ae8481bc0acf02cb085ed0f515122dcbd26addcae102cd1490"

-- | SHA-256 of FujiMod's `ffboot.bin` (build 9d934523), the only source of 'MarkerStub' bytes.
fujimodImageSha256 :: String
fujimodImageSha256 = "0d501a1bba7869b30214df71974f698bcdff0e93940ba8362e10bc42ccfa3ab1"

stockRecordSha256 :: String
stockRecordSha256 = "c1c0255e6ac971a26151a083cf38f45061a8c621904fcfdf5aef61a5f0567b6f"

newtype OfficialDat = OfficialDat Firmware

officialFirmware :: OfficialDat -> Firmware
officialFirmware (OfficialDat firmware) = firmware

readOfficialDat :: FilePath -> IO OfficialDat
readOfficialDat path = do
  firmware <- readFirmware path
  let FirmwareDigest digest = firmwareDigest firmware
  H.ensure (digest == officialDatSha256) "official DAT is not the pinned X-M1 1.50 FWUP0002.DAT"
  pure (OfficialDat firmware)

-- | The media windows an input may change; the image places each from the input except the boot records, since (a0)
-- runs the stock record. The plain image runs from its placement: image 4's plain-image loader `0x6a9844` reads
-- segment 6 from NAND only when the preloaded-flag getter `0x657184` returns 0, and otherwise (`0x6a98b8`) only
-- advances its load cursor (image-4 bytes, `lz/id4.dis`).
data Component = BootRecords | LoaderA | LoaderB | Image4 | Image5 | PlainImageWindow | BankRecordWindow
  deriving (Eq, Ord, Show, Enum, Bounded)

data Refusal
  = ContainerHeaderDiffers Int
  | RestoreListsDiffer
  | MainLengthDiffers
  | MissingWindow Component
  | MediaOutsideComponents Int
  deriving (Eq, Show)

refusalText :: Refusal -> String
refusalText refusal = case refusal of
  ContainerHeaderDiffers offset -> "input DAT header differs from the official DAT at byte " ++ hex offset
  RestoreListsDiffer -> "input DAT restore lists differ from the official DAT"
  MainLengthDiffers -> "input DAT main range length differs from the official DAT"
  MissingWindow component -> "official section table lacks the " ++ show component ++ " window"
  MediaOutsideComponents offset -> "input DAT differs from the official DAT at media " ++ hex offset ++ ", outside the boot records, loaders A and B, images 4 and 5, the plain image and the bank record"
  where hex = U.showHexWord . fromIntegral

data Admitted = Admitted
  { admittedFirmware :: Firmware
  , admittedChanged :: [Component]
  }

segmentWindow :: Firmware -> SegmentKind -> Maybe (Int,Int)
segmentWindow firmware kind = case [entry | Segment candidate entry <- firmwareSegments firmware, candidate == kind] of
  [entry] -> Just (fromIntegral (U.segFlash entry), fromIntegral (U.segFlash entry + U.segFlashLen entry))
  _ -> Nothing

componentWindow :: Firmware -> Component -> Maybe (Int,Int)
componentWindow firmware component = case component of
  BootRecords -> Just (0x40000,0x80000)
  LoaderA -> segmentWindow firmware PrimaryKernel
  LoaderB -> segmentWindow firmware CompanionKernel
  Image4 -> segmentWindow firmware Application4
  Image5 -> segmentWindow firmware Application5
  PlainImageWindow -> segmentWindow firmware PlainImage
  BankRecordWindow -> Just (fromIntegral L.recordFlash, fromIntegral (L.recordFlash + L.recordBlocks*L.blockBytes))

firstDifference :: B.ByteString -> B.ByteString -> Maybe Int
firstDifference a b
  | a == b = Nothing
  | B.take common a == B.take common b = Just common
  | otherwise = Just (narrow 0 common)
  where
    common = min (B.length a) (B.length b)
    narrow low count
      | count <= 1 = low
      | B.take half (B.drop low a) == B.take half (B.drop low b) = narrow (low+half) (count-half)
      | otherwise = narrow low half
      where half = count `div` 2

-- | Admits `input` when it differs from `reference` only in the main checksum word and inside
-- the 'Component' windows of the reference's section table.
admitInput :: Firmware -> Firmware -> Either Refusal Admitted
admitInput reference input = do
  let header firmware = B.take U.stagingLength (firmwareBytes firmware)
      checksumless bytes = B.take U.mainChecksumOffset bytes <> B.drop (U.mainChecksumOffset+4) bytes
  forM_ (firstDifference (checksumless (header reference)) (checksumless (header input))) $ \offset ->
    Left (ContainerHeaderDiffers (if offset < U.mainChecksumOffset then offset else offset+4))
  unless (firmwareAux1 reference == firmwareAux1 input && firmwareAux2 reference == firmwareAux2 input) (Left RestoreListsDiffer)
  let main = firmwareMain reference
      other = firmwareMain input
  unless (B.length main == B.length other) (Left MainLengthDiffers)
  windows <- forM [minBound .. maxBound] $ \component ->
    maybe (Left (MissingWindow component)) (\window -> Right (component,window)) (componentWindow reference component)
  let ordered = sortOn (fst . snd) windows
      gaps = [(start,end) | (start,end) <- zip (0 : map (snd . snd) ordered) (map (fst . snd) ordered ++ [B.length main]), start < end]
      piece bytes (start,end) = B.take (end-start) (B.drop start bytes)
  forM_ gaps $ \gap ->
    forM_ (firstDifference (piece main gap) (piece other gap)) $ \offset -> Left (MediaOutsideComponents (fst gap+offset))
  pure (Admitted input [component | (component,window) <- windows, piece main window /= piece other window])

-- | The 472 bytes FujiMod's `ffboot.bin` holds at `[0x103000,0x1031d8)`, read from that file.
newtype MarkerStub = MarkerStub B.ByteString

markerStubAddress :: Word32
markerStubAddress = 0x103000

readMarkerStub :: FilePath -> IO MarkerStub
readMarkerStub path = do
  bytes <- H.readRegular (32*1024*1024) =<< resolve path
  digest <- H.sha256 bytes
  H.ensure (digest == fujimodImageSha256) "marker stub source is not FujiMod's ffboot.bin 0d501a1b..."
  pure (MarkerStub (B.take 0x1d8 (B.drop (fromIntegral markerStubAddress) bytes)))

-- | 'Production' applies the record skips, the green-lamp GPIO word, the image-5 staging-read
-- skip and the preloaded flag. 'FujiModComparison' adds FujiMod's marker stub and reset literal,
-- and admits only the official DAT.
data Mechanism = Production | FujiModComparison MarkerStub

data PatchPurpose
  = SkipLoaderACopy | SkipLoaderBCopy | SkipImage4Decode | SkipSectionTableRead | PreloadedFlag
  | GreenLampLow | MarkerResetLiteral | SkipImage5StagingRead
  | ReportFailure RecordFailure | ForceFailure RecordFailure
  deriving (Eq, Show)

-- | The stock first record's failure branches, in blink-count order.
data RecordFailure = NandSetup | BlockScan | Trailer | ImageStep | PeerMissing
  deriving (Eq, Show, Enum, Bounded)

data Patch = Patch
  { patchAddress :: Word32
  , patchBefore :: Word32
  , patchAfter :: Word32
  , patchPurpose :: PatchPurpose
  } deriving (Eq, Show)

nop, movR0Zero :: Word32
nop = 0xe320f000
movR0Zero = 0xe3a00000

recordPatches :: [Patch]
recordPatches =
  [ Patch 0x1d4c 0xeb000172 nop SkipLoaderACopy
  , Patch 0x1d58 0xeb00016f nop SkipLoaderBCopy
  , Patch 0x1d5c 0xeb00013b movR0Zero SkipImage4Decode
  , Patch 0x1f5c 0xebffff98 nop SkipSectionTableRead
  -- Port 15 output-data row word of the GPIO init `0x25d4`, stored to `0xfff893c0`: pin 2, the
  -- green lamp (active low), stays lit from record start.
  , Patch 0x1cb8 0xffff000f 0xffff000b GreenLampLow
  ]

markerRecordPatches :: [Patch]
markerRecordPatches = [Patch 0x20 0x1800 markerStubAddress MarkerResetLiteral]

-- | The preloaded branch's NAND read of compressed image 5 at `0x6a97e8`, whose status gates image-5 entry.
image4Patches :: [Patch]
image4Patches = [Patch 0x6a97e8 0xebfffdcb movR0Zero SkipImage5StagingRead]

tablePatches :: [Patch]
tablePatches = [Patch 0x61c008 0 1 PreloadedFlag]

-- | `//replacement/record_failure:record-failure.bin`, linked at 'failureRoutineBase'.
newtype FailureRoutine = FailureRoutine B.ByteString

failureRoutineBase, failureRoutineLimit :: Word32
failureRoutineBase = 0x6000
failureRoutineLimit = 0x7000

failureRoutine :: B.ByteString -> Either String FailureRoutine
failureRoutine bytes
  | B.length bytes < 24 || B.length bytes `mod` 4 /= 0 || B.length bytes > fromIntegral (failureRoutineLimit - failureRoutineBase) = Left "failure routine is not a linked image of 24 to 4096 bytes"
  | any ((/= 0xea) . (`shiftR` 24) . U.word32At bytes) [0,4,8,12,20] || U.word32At bytes 16 `shiftR` 24 /= 0xeb = Left "failure routine lacks its entry table"
  | otherwise = Right (FailureRoutine bytes)

-- | An ARM branch at `site` to `target`; `opcode` holds the condition and link bits.
branchWord :: Word32 -> Word32 -> Word32 -> Word32
branchWord opcode site target = opcode .|. (((target - site - 8) `shiftR` 2) .&. 0xffffff)

-- | The four calls of the pad and power-hold release `0x1de8`, and the back-edge of the unbounded wait for core 1.
failurePatches :: [Patch]
failurePatches =
  [ patch 0x1f14 0xebffffb3 0xea000000 NandSetup
  , patch 0x1f54 0xebffffa3 0xea000000 BlockScan
  , patch 0x1f8c 0xebffff95 0xea000000 Trailer
  , patch 0x1fd4 0xebffff83 0xea000000 ImageStep
  , patch 0x2028 0x0afffff8 0x0a000000 PeerMissing
  ]
  where patch site before opcode failure = Patch site before (branchWord opcode site (failureRoutineBase + 4 * fromIntegral (fromEnum failure))) (ReportFailure failure)

-- | Makes the record take `failure`'s branch: the test before each call falls through, or core 1 (record 2, at
-- `0x10000`) never clears `0x40020004`.
forcedFailurePatch :: RecordFailure -> Patch
forcedFailurePatch failure = case failure of
  NandSetup -> skip 0x1f10 0x0a000001
  BlockScan -> skip 0x1f50 0x0a000001
  Trailer -> skip 0x1f88 0x1a000009
  ImageStep -> skip 0x1fd0 0x0a000001
  PeerMissing -> skip 0x11f4c 0xe5832004
  where skip site before = Patch site before nop (ForceFailure failure)

-- | Requires `[0,0x40000)` to be the reviewed stock record under 'recordPatches' alone.
admitStockRecord :: B.ByteString -> IO ()
admitStockRecord image = do
  digest <- H.sha256 =<< applyPatches 0 [patch { patchBefore = patchAfter patch, patchAfter = patchBefore patch } | patch <- recordPatches] (B.take 0x40000 image)
  H.ensure (digest == stockRecordSha256) "the parent's boot records differ from the stock records with the SD patches"

-- | SHA-256 of the reviewed `//replacement/record_failure:record-failure.bin`.
failureRoutineSha256 :: String
failureRoutineSha256 = "ef9e25f412c3a1204066a78536f7b28806b82e10b2f93cb9b04fd0e3180fddfb"

admitReviewedRoutine :: B.ByteString -> IO ()
admitReviewedRoutine bytes = do
  digest <- H.sha256 bytes
  H.ensure (digest == failureRoutineSha256) "the failure routine is not the reviewed record-failure.bin"

-- | Places the routine in erased record space and points the record's failure branches at it.
addFailureCodes :: FailureRoutine -> Maybe RecordFailure -> B.ByteString -> IO B.ByteString
addFailureCodes (FailureRoutine routine) forced image = do
  let (before,rest) = B.splitAt (fromIntegral failureRoutineBase) image
      (space,after) = B.splitAt (fromIntegral (failureRoutineLimit - failureRoutineBase)) rest
  H.ensure (B.length space == fromIntegral (failureRoutineLimit - failureRoutineBase) && B.all (== 0xff) space) "the failure routine's space is not erased"
  applyPatches 0 (failurePatches ++ maybe [] (pure . forcedFailurePatch) forced) (B.concat [before, routine, B.drop (B.length routine) space, after])

data Source = OfficialSource | InputSource | FujiModSource deriving (Eq, Show)

data PlacementName
  = BootRecordRegion | LoaderARegion | LoaderBRegion | Resource2Region | Resource3Region | TableRegion
  | Image4Region | Image5Region | PlainRegion | BankRecordRegion | MarkerStubRegion
  deriving (Eq, Show)

data Placement = Placement
  { placementName :: PlacementName
  , placementAddress :: Word32
  , placementBytes :: B.ByteString
  , placementSource :: Source
  }

data BankRecord = BankRecord
  { bankLoad :: Word32
  , bankLength :: Word32
  , bankCrc :: Word32
  , bankBuildId :: Word32
  , bankBssBegin :: Word32
  , bankBssEnd :: Word32
  , bankBytes :: B.ByteString
  }

data SdRamImage = SdRamImage
  { imageExtent :: Int
  , imagePlacements :: [Placement]
  , imagePatches :: [Patch]
  , imageBank :: Maybe BankRecord
  }

applyPatches :: Word32 -> [Patch] -> B.ByteString -> IO B.ByteString
applyPatches base patches bytes = do
  forM_ patches $ \patch -> do
    let offset = fromIntegral (patchAddress patch - base)
    H.ensure (patchAddress patch >= base && offset+4 <= B.length bytes) ("patch " ++ U.showHexWord (patchAddress patch) ++ " is outside its placement")
    H.ensure (U.word32At bytes offset == patchBefore patch) ("patch preimage differs at " ++ U.showHexWord (patchAddress patch))
  pure (replaceWords [WordPatch (FileOffset (fromIntegral (patchAddress patch - base))) (patchAfter patch) | patch <- patches] bytes)

-- | Fixed-image record checks of `replacement/first_stage/fixed_image.rs`, applied to the
-- window an input carries at `recordFlash`; an erased window holds no record.
bankRecord :: B.ByteString -> IO (Maybe BankRecord)
bankRecord window
  | B.all (== 0xff) window = pure Nothing
  | otherwise = do
      H.ensure (B.length window >= fromIntegral L.headerBytes) "bank record window is truncated"
      let word index = U.word32At window (4*index)
          (magic,load,size,crc) = (word 0,word 1,word 2,word 3)
          (build,begin,end,reserved) = (word 4,word 5,word 6,word 7)
          body = B.take (fromIntegral size - fromIntegral L.headerBytes) (B.drop (fromIntegral L.headerBytes) window)
      H.ensure (magic == L.recordMagic && load == L.imageBase) "bank record window holds neither erased fill nor a fixed-image record"
      H.ensure (size > L.headerBytes && size <= L.imageLimit - L.imageBase && fromIntegral size <= B.length window) "bank record length is outside its reservation"
      H.ensure (begin >= L.imageBase + size && begin <= end && end <= L.imageLimit && begin `mod` 4 == 0 && end `mod` 4 == 0 && reserved == 0) "bank record BSS bounds overlap the record or leave the reservation"
      H.ensure (R.crc32 body == crc) "bank record body CRC differs from its header"
      H.ensure (B.all (== 0xff) (B.drop (fromIntegral size) window)) "bank record window holds bytes after the record"
      pure (Just (BankRecord load size crc build begin end (B.take (fromIntegral size) window)))

wordAt :: Word32 -> B.ByteString -> Word32 -> Word32
wordAt base bytes address = U.word32At bytes (fromIntegral (address - base))

-- | `work` must exist; the decoder's frames and outputs live in `work/decode` for the call.
composeSdRamImage :: DecoderExecutable -> FilePath -> Mechanism -> OfficialDat -> Admitted -> IO SdRamImage
composeSdRamImage decoder work mechanism (OfficialDat official) (Admitted input changed) = do
  case mechanism of
    FujiModComparison _ -> H.ensure (null changed) "the FujiMod comparison composes the official DAT only"
    Production -> pure ()
  validateMediaLayout input
  let (recordExtra,stub) = case mechanism of
        Production -> ([],[])
        FujiModComparison (MarkerStub bytes) -> (markerRecordPatches,[Placement MarkerStubRegion markerStubAddress bytes FujiModSource])
  stockRecord <- mediaSlice official (FileOffset 0x40000) (ByteCount 0x40000)
  stockDigest <- H.sha256 stockRecord
  H.ensure (stockDigest == stockRecordSha256) "official first boot record differs from the reviewed stock record"
  record <- applyPatches 0 (recordPatches ++ recordExtra) stockRecord
  LiveTable _ (RamAddress plainAddress) (RegionBytes plainCount) <- liveTable input
  table <- applyPatches 0x61c000 tablePatches =<< mediaSlice input (FileOffset 0x140000) (ByteCount 0x400)
  let window kind = do
        entry <- segmentEntry input kind
        H.ensure (U.segFlag entry == 0 && U.segBss entry == 0 && U.segBssLen entry == 0 && U.segSize entry > 0 && U.segSize entry <= U.segFlashLen entry) ("unrecognized raw component " ++ show kind)
        pure entry
      raw name kind whole = do
        entry <- window kind
        let count = if whole then U.segFlashLen entry else U.segSize entry
        bytes <- mediaSlice input (FileOffset (fromIntegral (U.segFlash entry))) (ByteCount (fromIntegral count))
        pure (Placement name (U.segLoad entry) bytes InputSource)
  loaderA <- raw LoaderARegion PrimaryKernel True
  loaderB <- raw LoaderBRegion CompanionKernel True
  resource2 <- raw Resource2Region Resource2 False
  resource3 <- raw Resource3Region Resource3 False
  plainEntry <- segmentEntry input PlainImage
  H.ensure (U.segFlag plainEntry == 0 && U.segFlashLen plainEntry == fromIntegral plainCount) "plain-image extent descriptor disagrees with segment 6"
  plain <- mediaSlice input (FileOffset (fromIntegral (U.segFlash plainEntry))) (ByteCount plainCount)
  let decode = work </> "decode"
  ((RamAddress load4,decoded4),(RamAddress load5,decoded5)) <- bracket_ (createDirectory decode) (removeDirectoryRecursive decode) $
    (,) <$> decodeComponent decoder decode input Application4 <*> decodeComponent decoder decode input Application5
  entry4 <- segmentEntry input Application4
  entry5 <- segmentEntry input Application5
  H.ensure (toInteger load4 + toInteger (B.length decoded4) == toInteger (U.segBss entry4) && U.segBss entry4 + U.segBssLen entry4 == load5) "image-4 decode and BSS disagree with the image-5 load"
  H.ensure (toInteger load5 + toInteger (B.length decoded5) <= toInteger plainAddress && plainAddress + fromIntegral plainCount == U.segBss entry5) "image-5 decode or plain window disagrees with the image-5 BSS"
  image4 <- applyPatches load4 image4Patches decoded4
  bankWindow <- mediaSlice input (FileOffset (fromIntegral L.recordFlash)) (ByteCount (fromIntegral (L.recordBlocks*L.blockBytes)))
  bank <- bankRecord bankWindow
  bankPlacement <- case bank of
    Nothing -> pure []
    Just found -> do
      H.ensure (bankLoad found >= U.segBss entry4 && bankBssEnd found <= U.segBss entry4 + U.segBssLen entry4) "bank record leaves the image-4 BSS window"
      forM_ R.reservationPublications $ \(R.Publication _ address _ new) ->
        H.ensure (wordAt load4 decoded4 address == new) ("image 4 lacks the fixed-image reservation word at " ++ U.showHexWord address)
      pure [Placement BankRecordRegion (bankLoad found) (bankBytes found) InputSource]
  let extent = fromIntegral (U.segBss entry5 + U.segBssLen entry5)
      placements = sortOn placementAddress $
        [ Placement BootRecordRegion 0 record OfficialSource, loaderA, loaderB, resource2, resource3
        , Placement TableRegion 0x61c000 table InputSource
        , Placement Image4Region load4 image4 InputSource
        , Placement Image5Region load5 decoded5 InputSource
        , Placement PlainRegion plainAddress plain InputSource
        ] ++ bankPlacement ++ stub
      spans = [(fromIntegral (placementAddress p) :: Int, fromIntegral (placementAddress p) + B.length (placementBytes p)) | p <- placements]
  H.ensure (and [end <= start | ((_,end),(start,_)) <- zip spans (drop 1 spans)] && all ((<= extent) . snd) spans) "RAM image placements overlap or leave the image extent"
  when (any (\p -> placementName p == BankRecordRegion) placements) $
    H.ensure (L.imageLimit <= load5) "fixed-image reservation reaches image 5"
  pure (SdRamImage extent placements (recordPatches ++ recordExtra ++ tablePatches ++ image4Patches) bank)

renderImage :: SdRamImage -> B.ByteString
renderImage image = B.concat (go 0 (imagePlacements image))
  where
    go cursor [] = [B.replicate (imageExtent image - cursor) 0]
    go cursor (placement:rest) =
      let start = fromIntegral (placementAddress placement)
      in B.replicate (start - cursor) 0 : placementBytes placement : go (start + B.length (placementBytes placement)) rest

-- | The official 1024-byte configuration with `+0x10` bit 0 set, so `0xfff88084` stays 1 through the
-- ROM's `ffboot.bin` read.
powerHoldSystemConfig :: OfficialDat -> IO Config
powerHoldSystemConfig (OfficialDat official) = do
  source <- mediaSlice official (FileOffset 0) (ByteCount 0x1000)
  either H.failH pure (stockConfig (B.replicate 0x48 0 <> source) >>= powerHoldConfig)

-- | Offsets where `a` and `b` differ, with both bytes; the lengths must be equal.
byteDifferences :: B.ByteString -> B.ByteString -> [(Int,Word8,Word8)]
byteDifferences a b = go 0 a b
  where
    go base x y = case firstDifference x y of
      Nothing -> []
      Just offset -> (base+offset, B.index x offset, B.index y offset)
        : go (base+offset+1) (B.drop (offset+1) x) (B.drop (offset+1) y)

-- | A code extent in RAM: a function row of the x70view decomp index, or the bank record.
data CodeRange = CodeRange
  { rangeAddress :: Word32
  , rangeBytes :: Int
  , rangeName :: String
  } deriving (Eq, Show)

data RangeDifference = RangeDifference
  { differingRange :: CodeRange
  , differingBytes :: Int
  } deriving (Eq, Show)

-- | The `range` rows of an `xm1-decomp-index` TSV: kind, unit, section, address, offset, size,
-- SHA-256, name.
parseFunctionRanges :: B.ByteString -> Either String [CodeRange]
parseFunctionRanges text = mapM row [fields | line <- BC.lines text, let fields = BC.split '\t' line, take 1 fields == [BC.pack "range"]]
  where
    row fields = case map BC.unpack fields of
      [_, _, _, '0':'x':address, _, size, _, name] | [(a,"")] <- readHex address, [(n,"")] <- reads size, n > 0 ->
        Right (CodeRange a n name)
      other -> Left ("malformed function-range row: " ++ unwords other)

-- | The fixed-image record a RAM image carries at `imageBase`, header and body, up to the first of WRITABLE that
-- starts inside it: a bank's `.data` and other writable sections lie in its body and change at run time.
bankCodeRange :: B.ByteString -> [Word32] -> Maybe CodeRange
bankCodeRange image writable
  | B.length image >= base + 12 && U.word32At image base == L.recordMagic && U.word32At image (base+4) == L.imageBase =
      let end = minimum (L.imageBase + U.word32At image (base+8) : [start | start <- writable, start > L.imageBase])
      in Just (CodeRange L.imageBase (fromIntegral (end - L.imageBase)) "bank record")
  | otherwise = Nothing
  where base = fromIntegral L.imageBase

-- | The start addresses of the allocated writable sections (flag `W`, nonzero address) in `llvm-readelf -S` text,
-- the bank's `saclac-image.sections`.
parseWritableSections :: B.ByteString -> Either String [Word32]
parseWritableSections text = fmap concat $ forM rows $ \fields -> case fields of
  _name : kind : address : _offset : _size : _entry : flags : _ | 'W' `elem` flags, kind /= "NULL" -> case readHex address of
    [(value, "")] -> Right [value | value /= 0]
    _ -> Left ("malformed section address: " ++ address)
  _ -> Right []
  where
    rows = [words (drop 1 (dropWhile (/= ']') line)) | line <- lines (BC.unpack text), take 1 (dropWhile (== ' ') line) == "[", ']' `elem` line]

-- | The ranges whose bytes differ between `image` and `ram`, with the count of differing bytes.
-- Both must be the same length and contain every range.
codeDifferences :: [CodeRange] -> B.ByteString -> B.ByteString -> Either String [RangeDifference]
codeDifferences ranges image ram = do
  unless (B.length image == B.length ram) (Left "image and RAM lengths differ")
  fmap concat $ forM ranges $ \range -> do
    let start = fromIntegral (rangeAddress range)
        end = start + rangeBytes range
        piece = B.take (rangeBytes range) . B.drop start
    unless (end <= B.length image) (Left ("code range " ++ rangeName range ++ " leaves the image"))
    let ours = piece image
        theirs = piece ram
    pure [RangeDifference range count | ours /= theirs, let count = length (filter id (B.zipWith (/=) ours theirs))]
