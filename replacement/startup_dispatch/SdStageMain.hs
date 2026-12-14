{-# LANGUAGE OverloadedStrings #-}
module Main where

import qualified ArmElf as E
import Control.Monad (foldM, unless)
import qualified Data.Aeson as J
import Data.Aeson ((.=))
import Data.Aeson.Types (Pair)
import Data.Bits ((.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Builder as BB
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as L
import Data.List (isPrefixOf, sortOn)
import Data.Word (Word32)
import qualified Emulation.Image4Staging as I
import qualified Emulation.Sha256 as SHA
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import qualified Replacement.FixedImage.Layout as F
import qualified Replacement.FixedImage.Record as R
import Replacement.StartupDispatch.Admission (SdGeometry (..), checkSdMutants, deriveSdProof, sdProofValue)
import Replacement.StartupDispatch.Artifact (canonicalSource, sourceValue)
import System.Directory (canonicalizePath, createDirectory, renameFile)
import System.Environment (getArgs, getEnv, lookupEnv, setEnv)
import System.Exit (ExitCode (ExitSuccess))
import System.FilePath ((</>), addTrailingPathSeparator, isAbsolute, takeDirectory, takeFileName)

newtype Address = Address Word32 deriving (Eq, Ord)
newtype Token = Token B.ByteString

data ChargerPolicy = StockCharger | RefuseCharge FilePath

data Lane = LaneA | LaneB

data Span = Span Address Int

data Linked = Linked
  { linkedBody :: Span
  , linkedBss :: R.Bss
  , linkedEntry :: Address
  , linkedRust :: Address
  , linkedCodeEnd :: Address
  , linkedLaneA :: Span
  , linkedLaneB :: Span
  , linkedIdentity :: Span
  }

data Change = Change Address B.ByteString B.ByteString

addressWord :: Address -> Word32
addressWord (Address value) = value

spanAddress :: Span -> Address
spanAddress (Span address _) = address

spanBytes :: Span -> Int
spanBytes (Span _ count) = count

spanEnd :: Span -> Address
spanEnd (Span (Address start) count) = Address (start + fromIntegral count)

addressHex :: Address -> String
addressHex = U.showHexWord . addressWord

image4Base, publicationSite, modeCell, bankBase :: Address
image4Base = Address 0x61c400
publicationSite = Address 0x69cdf8
modeCell = Address 0x61c008
bankBase = Address F.imageBase

bodyBase :: Address
bodyBase = Address (F.imageBase + F.headerBytes)

offsetFrom :: Address -> Address -> Int
offsetFrom (Address base) (Address address) = fromIntegral address - fromIntegral base

slice :: Int -> Int -> B.ByteString -> B.ByteString
slice offset count = B.take count . B.drop offset

readSpan :: Address -> Span -> B.ByteString -> B.ByteString
readSpan base (Span address count) = slice (offsetFrom base address) count

containedBy :: Span -> Span -> Bool
containedBy outer inner = spanAddress outer <= spanAddress inner && spanEnd inner <= spanEnd outer

require :: Bool -> String -> Either String ()
require condition message = unless condition (Left message)

liftCheck :: Either String a -> IO a
liftCheck = either H.failH pure

aligned :: Word32 -> Address -> Bool
aligned alignment address = addressWord address `mod` alignment == 0

laneRows :: Lane -> Int
laneRows LaneA = 18
laneRows LaneB = 8

rowBytes :: Int
rowBytes = 32

laneBytes :: Lane -> Int
laneBytes lane = rowBytes * (1 + laneRows lane)

identityPrefix :: B.ByteString
identityPrefix = "XM1SDDSP" <> U.putWord32 1 <> U.putWord32 1

chargerRole :: ChargerPolicy -> Word32
chargerRole StockCharger = 1
chargerRole (RefuseCharge _) = 2

stagedIdentity :: ChargerPolicy -> Token -> B.ByteString
stagedIdentity policy (Token raw) = B.take 12 identityPrefix <> U.putWord32 (chargerRole policy) <> raw

tokenBytes :: Int
tokenBytes = 16

readToken :: FilePath -> IO Token
readToken path = do
  raw <- H.readRegular tokenBytes path
  H.ensure (B.length raw == tokenBytes && B.any (/= 0) raw) "token must be exactly 16 raw bytes and must not be all-zero"
  pure (Token raw)

linkedArtifact :: B.ByteString -> B.ByteString -> Either String Linked
linkedArtifact elfBytes body = do
  elf <- E.parseElf elfBytes
  let globals = E.globalSymbols elf
      symbol name = case [s | s <- globals, E.symbolName s == name, E.symbolSection s /= E.Undefined] of
        [s] -> Right s
        _ -> Left ("missing or ambiguous linked symbol: " ++ name)
      addr name = Address . E.symbolValue <$> symbol name
      inSection name s = case E.symbolSection s of
        E.InSection index | index >= 0, section : _ <- drop index (E.elfSections elf) -> do
          let start = toInteger (E.symbolValue s)
              lower = toInteger (E.sectionAddress section)
          require (E.sectionAllocated section && E.sectionType section == 1 && lower <= start
            && start + toInteger (E.symbolSize s) <= lower + toInteger (E.sectionSize section))
            ("linked symbol is not file-backed: " ++ name)
          pure section
        _ -> Left ("linked symbol does not name a file section: " ++ name)
      function name = do
        s <- symbol name
        section <- inSection name s
        let start = Address (E.symbolValue s)
        require (E.symbolKind s == E.FunctionSymbol && E.sectionExecutable section && aligned 4 start
          && E.symbolSize s /= 0 && E.symbolSize s `mod` 4 == 0) ("linked symbol is not an A32 function: " ++ name)
        pure (Span start (fromIntegral (E.symbolSize s)))
      object name count writable = do
        s <- symbol name
        section <- inSection name s
        let start = Address (E.symbolValue s)
        require (E.symbolKind s == E.ObjectSymbol && not (E.sectionExecutable section) && aligned 32 start
          && E.sectionWritable section == writable && E.symbolSize s == fromIntegral count)
          ("linked object has unexpected extent, alignment or file permissions: " ++ name)
        pure (Span start count)
  start <- addr "__fixed_body_start"
  end <- addr "__fixed_body_end"
  bssStart <- addr "__fixed_bss_start"
  bssEnd <- addr "__fixed_bss_end"
  codeEnd <- addr "__startup_sd_code_end"
  entry <- function "xm1_startup_dispatch_entry"
  rust <- function "xm1_startup_dispatch"
  laneA <- object "XM1_STARTUP_SD_A" (laneBytes LaneA) True
  laneB <- object "XM1_STARTUP_SD_B" (laneBytes LaneB) True
  identity <- object "XM1_STARTUP_SD_IDENTITY" rowBytes False
  let file = Span start (B.length body)
      dataSpans = sortOn spanAddress [laneA, laneB, identity]
  require (start == bodyBase && end == spanEnd file && end <= bssStart && bssStart <= bssEnd
    && bssEnd <= Address F.imageLimit && aligned 4 bssStart && aligned 4 bssEnd) "linked body and BSS leave the fixed image layout"
  require (spanAddress entry == start && Address (E.elfEntry elf) == start && spanEnd entry <= spanAddress rust
    && spanEnd rust <= codeEnd && aligned 4 codeEnd) "linked entry, Rust function or code-end bounds differ"
  let adapter = readSpan start entry body
  require (B.length adapter == 28
    && map (U.word32At adapter) [0,4,8,12,20,24] ==
      [0xe92d4830,0xe28db00c,0xe24dd020,0xe28d1004,0xe24bd00c,0xe8bd8830]
    && U.word32At adapter 16 .&. 0xff000000 == 0xeb000000
    && E.directBranchTarget (addressWord start + 16) (U.word32At adapter 16) == Just (addressWord (spanAddress rust)))
    "linked adapter words do not match the canonical entry ABI"
  require (all (containedBy file) dataSpans && all ((>= codeEnd) . spanAddress) dataSpans
    && and (zipWith (<=) (map spanEnd dataSpans) (map spanAddress (drop 1 dataSpans)))) "linked objects overlap code, one another or the end of the body"
  bindElfBytes elf file bssStart bssEnd body
  require (all (\region -> B.all (== 0) (readSpan start region body)) [laneA, laneB]) "linked lane preimages are not zero"
  require (readSpan start identity body == identityPrefix <> B.replicate tokenBytes 0) "linked identity preimage differs"
  pure (Linked file (R.Bss (addressWord bssStart) (addressWord bssEnd)) (spanAddress entry) (spanAddress rust) codeEnd laneA laneB identity)

bindElfBytes :: E.Elf -> Span -> Address -> Address -> B.ByteString -> Either String ()
bindElfBytes elf file bssStart bssEnd body = do
  let sections = filter (\s -> E.sectionAllocated s && E.sectionSize s /= 0) (E.elfSections elf)
      (nobits, carried) = (filter ((== 8) . E.sectionType) sections, filter ((/= 8) . E.sectionType) sections)
      bounds s = (toInteger (E.sectionAddress s), toInteger (E.sectionAddress s) + toInteger (E.sectionSize s))
      within low high s = let (start,end) = bounds s in toInteger (addressWord low) <= start && end <= toInteger (addressWord high)
      base = spanAddress file
  require (all (within bssStart bssEnd) nobits) "ELF NOBITS section leaves linked BSS"
  end <- foldM (\cursor section -> do
    require (within base (spanEnd file) section) "ELF allocated file section leaves linked body"
    let at = offsetFrom base (Address (E.sectionAddress section))
        count = fromIntegral (E.sectionSize section)
        offset = fromIntegral (E.sectionOffset section)
    require (cursor <= at && B.all (== 0) (slice cursor (at - cursor) body)
      && slice offset count (E.elfBytes elf) == slice at count body) "linked BIN does not match the allocated ELF sections"
    pure (at + count)) 0 (sortOn E.sectionAddress carried)
  require (B.all (== 0) (B.drop end body)) "linked BIN contains bytes beyond allocated ELF sections"

branchPublication :: Address -> Either String R.Publication
branchPublication target = do
  let site = addressWord publicationSite
      delta = toInteger (addressWord target) - (toInteger site + 8)
      opcode = 0xea000000 .|. (fromInteger (delta `div` 4) .&. 0xffffff)
  require (delta `mod` 4 == 0 && delta >= -0x2000000 && delta < 0x2000000
    && E.directBranchTarget site opcode == Just (addressWord target)) "linked entry is outside the A32 branch range"
  R.publication site 0xe92d4830 opcode

publicationChange :: R.Publication -> Change
publicationChange (R.Publication _ address before after) = Change (Address address) (U.putWord32 before) (U.putWord32 after)

compareImages :: Address -> [Change] -> B.ByteString -> B.ByteString -> Either String ()
compareImages base changes plain candidate = do
  require (B.length plain == B.length candidate) "plain and candidate image extents differ"
  end <- foldM compareChange 0 (sortOn (\(Change at _ _) -> at) changes)
  require (B.drop end plain == B.drop end candidate) "candidate differs after the last authorized span"
  where
    equalRange start end = slice start (end - start) plain == slice start (end - start) candidate
    compareChange cursor (Change address before after) = do
      let at = offsetFrom base address
          count = B.length after
      require (at >= cursor && at + count <= B.length plain && B.length before == count) "authorized change is overlapping or out of bounds"
      require (equalRange cursor at) ("candidate differs before authorized span at " ++ addressHex address)
      require (slice at count plain == before && slice at count candidate == after) ("authorized span differs at " ++ addressHex address)
      pure (at + count)

placeIdentity :: Linked -> B.ByteString -> B.ByteString -> B.ByteString
placeIdentity linked identity body = B.take start body <> identity <> B.drop (start + rowBytes) body
  where start = offsetFrom bodyBase (spanAddress (linkedIdentity linked))

chargerEntry :: Address
chargerEntry = Address 0x6b5b40

chargerRefusal :: Either String [R.Publication]
chargerRefusal = sequence
  [ R.publication (addressWord chargerEntry) 0xe92d4830 0xe3a00000
  , R.publication (addressWord chargerEntry + 4) 0xe28db00c 0xe12fff1e
  ]

chargerCallers :: [Word32]
chargerCallers =
  [ 0x6b5d08, 0x6b5fc0, 0x6b6008, 0x6b609c, 0x6b6130
  , 0x6b6230, 0x6b6324, 0x6b642c, 0x6b6544, 0x6b659c
  ]

proveChargerRefusal :: B.ByteString -> Either String [J.Value]
proveChargerRefusal boot = do
  let site = addressWord chargerEntry
      word = U.word32At boot . fromIntegral
  require (B.length boot >= fromIntegral (maximum chargerCallers + 4)) "charger proof leaves the emitted image"
  require (map word [site, site + 4] == [0xe3a00000, 0xe12fff1e])
    "charger entry is not an unconditional zero return through LR"
  require (word (site + 8) == 0xe24dd018) "charger body after the refusal differs from stock"
  traverse (\caller -> do
    let opcode = word caller
    require (opcode .&. 0xff000000 == 0xeb000000 && E.directBranchTarget caller opcode == Just site)
      ("stock charger call does not enter the refusal at " ++ U.showHexWord caller)
    pure (J.object ["bl" .= caller, "target" .= site, "return" .= (caller + 4)])) chargerCallers

noChargeProof :: Linked -> B.ByteString -> B.ByteString -> B.ByteString -> B.ByteString -> Either String J.Value
noChargeProof linked identity record reference candidate = do
  let ram = Address 0
      identityAddress = addressWord (spanAddress (linkedIdentity linked))
      slot = Span (Address (identityAddress + 12)) 20
      integrity = Span (Address (addressWord bankBase + 12)) 8
      replace extent final = Change (spanAddress extent) (readSpan ram extent reference) final
      replaceWord address value bytes =
        let at = fromIntegral address in B.take at bytes <> U.putWord32 value <> B.drop (at + 4) bytes
      site = addressWord chargerEntry
  require (digest reference == "3b8c5dd49e947d36b8293a20daffa8e8003a6a2d268d63b9bb6c44256c629d82")
    "no-charge staging requires the pinned unguarded dispatcher FFBOOT"
  require (B.drop 16 identity /= readSpan ram (Span (Address (identityAddress + 16)) tokenBytes) reference)
    "no-charge identity reuses the unguarded token"
  refusal <- chargerRefusal
  let verify bytes = do
        callers <- proveChargerRefusal bytes
        compareImages ram (map publicationChange refusal ++
          [replace integrity (slice 12 8 record), replace slot (B.drop 12 identity)]) reference bytes
        pure callers
      controls =
        [ ("nonzero-return" :: String, site, 0xe3a00001)
        , ("displaced-body-reachable", site + 4, 0xe1a00000)
        , ("effect-before-return", site, 0xe5800000)
        , ("changed-caller", 0x6b5d08, 0xe1a00000)
        , ("extra-image4-word", site + 12, 0xe1a00000)
        ]
  calls <- verify candidate
  mapM_ (\(name, address, value) -> case verify (replaceWord address value candidate) of
    Left _ -> pure ()
    Right _ -> Left ("no-charge admission accepted control " ++ name)) controls
  pure (J.object
    [ "unguarded_ffboot_sha256" .= digest reference
    , "leaf" .= J.object (spanFields (Span chargerEntry 8) candidate)
    , "known_direct_callers" .= calls
    , "adverse_controls" .= [name | (name, _, _) <- controls]
    ])

stageDat :: I.Tools -> I.ScratchDirectory -> B.ByteString -> B.ByteString -> B.ByteString -> IO B.ByteString
stageDat tools scratch dat image4 record = do
  imageOnly <- I.candidateDat <$> I.runImage4Staging tools scratch dat dat image4
  parsed <- liftCheck (U.parseContainer imageOnly)
  let parts = U.parsedParts parsed
  finalParts <- liftCheck (R.stageRecord record parts)
  candidate <- liftCheck (U.rebuildContainer parsed finalParts)
  checked <- U.parsedParts <$> liftCheck (U.parseContainer candidate)
  restored <- liftCheck (R.restoreRecord parts checked)
  H.ensure (restored == parts) "record staging changed DAT outside the fixed record window"
  pure candidate

runBuilder :: FilePath -> FilePath -> FilePath -> Maybe FilePath -> FilePath -> IO ()
runBuilder builder decoder source candidate output = do
  let arguments = [decoder, "build", source] ++ maybe [] (\path -> ["--candidate", path]) candidate ++ [output]
  (stopped, status, _, errors) <- H.runBounded 120000000 1048576 builder arguments B.empty
  H.ensure (not stopped && status == ExitSuccess) ("SD builder failed: " ++ C.unpack errors)

digest :: B.ByteString -> String
digest = SHA.sha256Hex . SHA.sha256

blobValue :: B.ByteString -> J.Value
blobValue bytes = J.object ["bytes" .= B.length bytes, "sha256" .= digest bytes]

hexBytes :: B.ByteString -> String
hexBytes = C.unpack . L.toStrict . BB.toLazyByteString . BB.byteStringHex

publicationValue :: R.Publication -> J.Value
publicationValue (R.Publication _ address before after) = J.object
  ["address" .= address, "before" .= before, "after" .= after]

spanFields :: Span -> B.ByteString -> [Pair]
spanFields extent bytes =
  [ "address" .= addressWord (spanAddress extent)
  , "bytes" .= spanBytes extent
  , "sha256" .= digest (readSpan (Address 0) extent bytes)
  ]

viewWindows :: B.ByteString -> Span -> [J.Value]
viewWindows ffboot (Span start count) = go start count
  where
    go _ 0 = []
    go address remaining =
      let n = min remaining (7 * rowBytes)
          extent = Span address n
      in J.object (["planned_high_address" .= (addressWord address .|. 0x40000000)] ++ spanFields extent ffboot)
        : go (spanEnd extent) (remaining - n)

laneValue :: Lane -> Span -> B.ByteString -> J.Value
laneValue lane extent ffboot = J.object
  ([ "capacity" .= laneRows lane
   , "planned_windows" .= viewWindows ffboot extent
   ] ++ spanFields extent ffboot)

outputDirectory :: FilePath -> FilePath -> IO FilePath
outputDirectory work given = do
  parent <- canonicalizePath (takeDirectory given)
  let name = takeFileName given
  H.ensure (name `notElem` ["", ".", ".."] && addTrailingPathSeparator work `isPrefixOf` addTrailingPathSeparator parent)
    "output must be a new directory beneath XM1_RUN_WORK"
  let output = parent </> name
  createDirectory output
  pure output

main :: IO ()
main = do
  rawArguments <- getArgs
  let (policy, arguments) = case reverse rawArguments of
        reference : "--no-charge" : rest -> (RefuseCharge reference, reverse rest)
        _ -> (StockCharger, rawArguments)
  case arguments of
    [encoder,rebuild,decoderArg,builderArg,elfPath,binPath,sourceArg,imagePath,loaderAPath,loaderBPath,tokenPath,outArg] -> do
      work <- getEnv "XM1_RUN_WORK" >>= canonicalizePath
      result <- getEnv "XM1_RUN_RESULT" >>= canonicalizePath
      setEnv "TMPDIR" work
      scratch <- I.validateScratchDirectory work
      workspace <- lookupEnv "BUILD_WORKSPACE_DIRECTORY"
      let input path = if isAbsolute path then path else maybe path (</> path) workspace
          maxDat = 64 * 1024 * 1024
          maxBoot = 32 * 1024 * 1024
      sourcePath <- canonicalizePath (input sourceArg)
      dat <- H.readRegular maxDat sourcePath
      original <- H.readRegular 0x300000 (input imagePath)
      loaderA <- H.readRegular 0x20000 (input loaderAPath)
      loaderB <- H.readRegular 0x20000 (input loaderBPath)
      source <- either (H.failH . show) pure (canonicalSource dat original loaderA loaderB)
      elf <- canonicalizePath elfPath >>= H.readRegular (4 * 1024 * 1024)
      bin <- canonicalizePath binPath >>= H.readRegular (fromIntegral (F.imageLimit - F.imageBase - F.headerBytes))
      linked <- liftCheck (linkedArtifact elf bin)
      let geometry = SdGeometry (addressWord (linkedEntry linked)) (addressWord (linkedCodeEnd linked))
            (addressWord (spanAddress (linkedLaneA linked))) (addressWord (spanAddress (linkedLaneB linked)))
      _ <- either (H.failH . show) pure (deriveSdProof geometry bin)
      token@(Token rawToken) <- readToken (input tokenPath)
      let expectedIdentity = stagedIdentity policy token
      extraPublications <- case policy of
        StockCharger -> pure []
        RefuseCharge _ -> liftCheck chargerRefusal
      branch <- liftCheck (branchPublication (linkedEntry linked))
      let publications = branch : R.reservationPublications ++ extraPublications
          changes = map publicationChange publications
      stagedImage <- liftCheck (R.applyPublications R.Image4 (R.LoadAddress (addressWord image4Base)) publications original)
      liftCheck (compareImages image4Base changes original stagedImage)
      let body = placeIdentity linked expectedIdentity bin
          buildId = R.crc32 (body <> B.concat [U.putWord32 word | R.Publication _ address before after <- publications, word <- [address,before,after]])
          bounds = R.BodyBounds (addressWord bodyBase) (addressWord (spanEnd (linkedBody linked)))
      record <- liftCheck (R.makeRecord (R.BuildId buildId) bounds (linkedBss linked) body)
      decoder <- canonicalizePath decoderArg
      builder <- canonicalizePath builderArg
      candidate <- stageDat (I.Tools encoder rebuild decoder) scratch dat stagedImage record
      H.withTemporaryAt work "startup-dispatch-sd-" $ \temp -> do
        let candidatePath = temp </> "candidate.DAT"
            plainPath = temp </> "plain-sd1"
            stagedPath = temp </> "dispatch-sd1"
        B.writeFile candidatePath candidate
        runBuilder builder decoder sourcePath Nothing plainPath
        runBuilder builder decoder sourcePath (Just candidatePath) stagedPath
        plainBoot <- H.readRegular maxBoot (plainPath </> "ffboot.bin")
        ffboot <- H.readRegular maxBoot (stagedPath </> "ffboot.bin")
        plainSys <- H.readRegular 4096 (plainPath </> "ffsys.bin")
        ffsys <- H.readRegular 4096 (stagedPath </> "ffsys.bin")
        H.ensure (B.length ffsys == 1024 && ffsys == plainSys) "FFSYS differs from the plain production SD1 image"
        let bankChange = Change bankBase (B.replicate (B.length record) 0) record
            ram = Address 0
            carriedBody = readSpan ram (linkedBody linked) ffboot
            identity = linkedIdentity linked
            carriedIdentity = readSpan ram identity ffboot
        liftCheck (compareImages ram (bankChange : changes) plainBoot ffboot)
        H.ensure (readSpan ram (Span modeCell 4) ffboot == U.putWord32 1) "final SD1 preloaded-mode cell is not 1"
        proof <- either (H.failH . show) pure (deriveSdProof geometry carriedBody)
        mutants <- either (H.failH . show) pure (checkSdMutants geometry carriedBody)
        H.ensure (carriedIdentity == expectedIdentity) "final SD1 immutable identity differs"
        chargeFields <- case policy of
          StockCharger -> pure []
          RefuseCharge path -> do
            reference <- H.readRegular maxBoot (input path)
            charge <- liftCheck (noChargeProof linked expectedIdentity record reference ffboot)
            pure ["no_charge" .= charge]
        let R.Bss bssStart bssEnd = linkedBss linked
            receipt = J.encode (J.object $
              [ "schema" .= (1 :: Int)
              , "qualification" .= ("emitted-artifact-only" :: String)
              , "route" .= ("stock-first-boot-record-sd1" :: String)
              , "source" .= sourceValue source
              , "linked_elf" .= blobValue elf
              , "linked_bin_zero_token" .= blobValue bin
              , "image4" .= blobValue stagedImage
              , "image4_at_sd1" .= blobValue (readSpan ram (Span image4Base (B.length stagedImage)) ffboot)
              , "candidate_dat" .= blobValue candidate
              , "ffboot" .= blobValue ffboot
              , "ffsys" .= blobValue ffsys
              , "plain_sd1_ffboot" .= blobValue plainBoot
              , "plain_sd1_ffsys" .= blobValue plainSys
              , "publications" .= map publicationValue publications
              , "mode_cell" .= addressWord modeCell
              , "layout" .= J.object
                  [ "image4_load" .= addressWord image4Base
                  , "image_base" .= F.imageBase, "image_limit" .= F.imageLimit
                  , "record_magic" .= F.recordMagic, "record_flash" .= F.recordFlash
                  , "record_blocks" .= F.recordBlocks, "block_bytes" .= F.blockBytes
                  , "header_bytes" .= F.headerBytes, "record_bytes" .= B.length record
                  , "record_sha256" .= digest (readSpan ram (Span bankBase (B.length record)) ffboot)
                  , "record_crc32" .= U.word32At record 12, "build_id" .= buildId
                  , "body" .= J.object (spanFields (linkedBody linked) ffboot)
                  , "bss_start" .= bssStart, "bss_end" .= bssEnd
                  , "entry" .= addressWord (linkedEntry linked), "rust_entry" .= addressWord (linkedRust linked)
                  , "code_end" .= addressWord (linkedCodeEnd linked)
                  ]
              , "identity" .= J.object
                  ([ "wire_hex" .= hexBytes carriedIdentity, "token_hex" .= hexBytes rawToken
                   , "schema" .= (1 :: Word32), "role" .= chargerRole policy
                   , "planned_windows" .= viewWindows ffboot identity
                   ] ++ spanFields identity ffboot)
              , "lanes" .= J.object
                  [ "header_bytes" .= rowBytes, "row_bytes" .= rowBytes
                  , "A" .= laneValue LaneA (linkedLaneA linked) ffboot
                  , "B" .= laneValue LaneB (linkedLaneB linked) ffboot
                  ]
              , "emitted_proof" .= sdProofValue proof
              , "adverse_controls" .= mutants
              ] ++ chargeFields) <> "\n"
        output <- outputDirectory work (input outArg)
        renameFile candidatePath (output </> "candidate.DAT")
        renameFile (stagedPath </> "ffboot.bin") (output </> "ffboot.bin")
        renameFile (stagedPath </> "ffsys.bin") (output </> "ffsys.bin")
        B.writeFile (output </> "image4.bin") stagedImage
        let receiptName = "startup-dispatch-sd.json"
        L.writeFile (output </> receiptName) receipt
        L.writeFile (result </> receiptName) receipt
    _ -> H.failH "usage: stage-startup-dispatch-sd ENCODER REBUILD DECODER SD_BUILDER ELF BIN SOURCE_DAT IMAGE4 LOADER_A LOADER_B TOKEN OUTDIR [--no-charge UNGUARDED_FFBOOT]"
