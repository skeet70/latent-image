-- | The mount, the directory search and the file read of X-M1 1.50 and of the owned reader over one card image.
--
-- Both roles run whole. Their only stand-ins are the ones in 'standIns': the device state, the sector read, the mapping
-- cache in front of it, the free-cluster scan and the divisions. The card lies in guest memory at 'cardBase'.
-- Stock leaves bits 6 and 7 of an exFAT entry's attributes as its stack had them, so they are not compared.
module Cases
  ( Card (..)
  , CardFile (..)
  , Damage (..)
  , Outcome (..)
  , Check (..)
  , parseCards
  , damageCard
  , cardCode
  , cardImage
  , checks
  , refusals
  , smallCard
  , probeExtent
  , region
  , zeros
  , stockRegions
  , stockMount
  , memory
  , result
  , cardBase
  ) where

import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import Replacement.FileService.Native

data CardFile = CardFile {filePath :: String, fileCluster, fileSize, fileValid :: Word32, fileIndex :: Int}

data Card = Card
  { cardName :: String
  , cardCapacity :: Word32
  , cardGeometry :: [(String, Word32)]
  , cardFiles :: [CardFile]
  }

parseCards :: String -> Either String [Card]
parseCards text = mapM card [fields | "card" : fields <- rows]
  where
    rows = map (split '\t') (lines text)
    card (name : capacity : numbers) | length numbers == length geometryNames =
      Right (Card name (read capacity) (zip geometryNames (map read numbers)) [file | "file" : owner : fields <- rows, owner == name, Just file <- [parseFile fields]])
    card row = Left ("cards.tsv: " ++ unwords row)
    parseFile [path, cluster, size, valid, index] = Just (CardFile path (read cluster) (read size) (read valid) (read index))
    parseFile _ = Nothing
    split separator line = case break (== separator) line of
      (field, _ : rest) -> field : split separator rest
      (field, []) -> [field]

geometryNames :: [String]
geometryNames = ["partition", "cluster_sectors", "fat_start", "fat_sectors", "data_start", "root", "root_entries", "clusters", "bitmap_first", "bitmap_bytes"]

geometry :: Card -> String -> Word32
geometry card name = M.fromList (cardGeometry card) M.! name

exfat, fixedRoot :: Card -> Bool
exfat card = cardName card == "exfat"
fixedRoot card = geometry card "root_entries" /= 0

data Damage = UnsignedTable | UnsignedBoot | NoTables deriving (Eq, Show, Enum, Bounded)

damageCard :: Card -> Damage -> B.ByteString -> B.ByteString
damageCard card damage = put at 0
  where
    boot = 512 * fromIntegral (geometry card "partition")
    at = case damage of
      UnsignedTable -> 510
      UnsignedBoot -> boot + 510
      NoTables -> boot + (if exfat card then 110 else 16)
    put place byte bytes = B.take place bytes <> B.cons byte (B.drop (place + 1) bytes)

-- Guest layout --------------------------------------------------------------------------------

cardBase, records, bootBuffer, bitmapCache, directoryBuffer, handles, search, openFile, clusterTable, fileBuffer, output, status, request, page, words', pathText :: Word32
cardBase = 0x1000000
records = 0xd00000
bootBuffer = 0xd10000
bitmapCache = 0xd11000
directoryBuffer = 0xd12000
handles = 0xd13000
search = 0xd14000
openFile = 0xd15000
clusterTable = 0xd16000
fileBuffer = 0xd17000
output = 0xd18000
status = 0xd1a000
request = 0xd1b000
page = 0xd1c000
words' = 0xd1f000
pathText = 0xd1e000

-- | Where `probe.ld` links the owned reader.
probeExtent :: Extent
probeExtent = Extent 0xc00000 0xc10000

imageBase, stockBase :: Word32
imageBase = 0x4d000
stockBase = 0x61c400

-- | Stock's image 4 with the stand-ins, then the card.
cardImage :: Card -> B.ByteString -> B.ByteString -> B.ByteString
cardImage card image4 bytes = foldl patch laid [(at, words32le code) | (at, code) <- standIns card]
  where
    padTo at done = done <> B.replicate (fromIntegral (at - imageBase) - B.length done) 0
    laid = padTo cardBase (padTo stockBase B.empty <> image4) <> bytes
    patch done (at, code) = let place = fromIntegral (at - imageBase) in B.take place done <> code <> B.drop (place + B.length code) done

standIns :: Card -> [(Word32, [Word32])]
standIns card =
  [ (0x709b10, load 12 records ++ load 3 (cardCapacity card) ++ [0xe58c3004, 0xe3a03007, 0xe58c307c, 0xe3a00000, ret]) -- capacity and class 7
  , (0x6f4f04, readSectors), (0x6f4fa8, readSectors), (0x700cd8, readSectors)
  , (0x720b20, [0xe59dc000, 0xe3a03000, 0xe58c3000] ++ load 0 cardBase ++ [0xe0800482, ret]) -- status 0 and the sector's place
  , (0x7056c8, [0xe3a00000, ret]), (0x702c18, [0xe3a00000, ret]), (0x720064, load 12 0x95aee8 ++ [0xe3a03000, 0xe58c3000, ret])
  , (0x4d978, divide ++ [ret]), (0x4da6c, divide ++ [ret]), (0x89aa90, divide ++ [ret])
  , (0x89bed0, 0xe1a01002 : divide ++ [0xe3a01000, ret]) -- 64-bit operands below 2^32
  ]
  where
    ret = 0xe12fff1e
    -- push; r12 = the card + 512 r1; copy 512 r2 bytes to r3; return 0
    readSectors = [0xe92d47f0] ++ load 12 cardBase ++ [0xe08cc481, 0xe1a02482, 0xe8bc47f0, 0xe8a347f0, 0xe2522020, 0x1afffffb, 0xe3a00000, 0xe8bd87f0]
    -- r0 = r0 / r1 and r1 the remainder, bit by bit
    divide = [0xe1a02001, 0xe1a03000, 0xe3a00000, 0xe3a01000, 0xe3a0c020, 0xe1b03083, 0xe0a11001, 0xe1510002, 0x20411002, 0xe0a00000, 0xe25cc001, 0x1afffff8]

load :: Word32 -> Word32 -> [Word32]
load register value = [0xe3000000 .|. immediate (value .&. 0xffff), 0xe3400000 .|. immediate (value `shiftR` 16)]
  where immediate part = ((part .&. 0xf000) `shiftL` 4) .|. (register `shiftL` 12) .|. (part .&. 0xfff)

cardCode :: Card -> B.ByteString -> Code
cardCode card bytes = Code
  { codeImageBase = imageBase
  , codeExtents = [("reader", probeExtent)]
  , codeStockFunctions = []
  , codeRetained =
      [ ("divisions", Extent 0x4d978 0x4dac0), ("sector-reads", Extent 0x6f4f00 0x6f5100), ("filesystem", Extent 0x700000 0x70f000)
      , ("mapping-cache", Extent 0x720000 0x721000), ("names", Extent 0x781ec0 0x781f00), ("capacities", Extent 0x8144f8 0x814548)
      , ("cluster-sizes", Extent 0x829800 0x829a00), ("wide-divisions", Extent 0x89aa80 0x89bf80)
      , ("card", Extent cardBase (cardBase + fromIntegral (B.length bytes))) ]
  , codeRetainedFunctions = [(at, 4 * fromIntegral (length code)) | (at, code) <- standIns card] ++ stockFunctions
  }

stockFunctions :: [(Word32, Word32)]
stockFunctions =
  [ (0x702444, 60), (0x7020fc, 144), (0x703b88, 84), (0x704014, 148), (0x7044f4, 836), (0x704c14, 1288), (0x705734, 2156), (0x707120, 644)
  , (0x707644, 1744), (0x7082c0, 216), (0x7083fc, 100), (0x708460, 116), (0x708554, 584), (0x709390, 768), (0x709cd8, 28), (0x70a2b4, 68)
  , (0x70a2f8, 36), (0x70a4dc, 216), (0x70e034, 88), (0x70e574, 96), (0x70e5d4, 60), (0x70e610, 44), (0x70e63c, 20), (0x70e664, 96)
  , (0x70e6c4, 132), (0x70e8d8, 140), (0x70e964, 92), (0x70ed10, 72), (0x70ed58, 108) ]

-- Cases ----------------------------------------------------------------------------------------

-- | What a role answered, in words that both roles can be reduced to.
newtype Outcome = Outcome String deriving (Eq)

instance Show Outcome where
  show (Outcome text) = text

data Check = Check
  { checkName :: String
  , checkStock :: Scenario
  , checkStockOutcome :: Observation -> Outcome
  , checkOwned :: (Word32, Word32) -> Scenario
  -- ^ From the addresses of the probe's mount and file entries.
  , checkOwnedOutcome :: Observation -> Outcome
  , checkExpected :: (Outcome, Outcome)
  -- ^ Stock's and the owned reader's.
  , checkReason :: Maybe String
  -- ^ Why the two differ.
  }

scenario :: String -> [DataRegion] -> [Call] -> Scenario
scenario name regions calls = Scenario name 0x705734 regions calls [] [] Nothing

region :: String -> Word32 -> B.ByteString -> DataRegion
region name at bytes = DataRegion name at bytes bytes

zeros :: Int -> B.ByteString
zeros size = B.replicate size 0

-- | Bytes with words, halves and bytes put at offsets.
filled :: Int -> [(Int, B.ByteString)] -> B.ByteString
filled size = foldl (\done (at, part) -> B.take at done <> part <> B.drop (at + B.length part) done) (zeros size)

half :: Word32 -> B.ByteString
half = B.take 2 . word32le

stockRegions :: [DataRegion]
stockRegions =
  [ region "records" records (zeros 0x3600), region "boot-buffer" bootBuffer (zeros 0x200), region "bitmap-cache" bitmapCache (zeros 0x208)
  , region "directory-buffer" directoryBuffer (zeros 0x400), region "handles" handles (zeros 0x100)
  , region "pointers" 0x8fc878 (words32le [0, records, handles, bitmapCache, 0, 0, bootBuffer, 0, directoryBuffer, 0])
  , region "handle-count" 0x944468 (word32le 1), region "directory-tag" 0x95aee8 (zeros 4) ]

stockMount :: Call
stockMount = Call 0x705734 [0, 0, 0] [] True

ownedRequest :: Card -> String -> Word32 -> [DataRegion]
ownedRequest card name bytes =
  [ region "request" request (words32le [0, cardCapacity card, pathText, fromIntegral (length name), output, bytes])
  , region "session" page (zeros 0x1000), region "words" words' (zeros 0x40), region "path" pathText (C.pack (name ++ replicate (0x100 - length name) '\0'))
  , region "output" output (zeros 0x1000) ]

memory :: Word32 -> Observation -> B.ByteString
memory at observation = maybe B.empty unhex (lookup (hexWord at) (observationMemory observation))
  where
    unhex ('0' : 'x' : rest) = unhex rest
    unhex text = B.pack (pairs text)
    pairs (a : b : rest) = read ("0x" ++ [a, b]) : pairs rest
    pairs _ = []

wordAt, halfAt, byteAt :: B.ByteString -> Int -> Word32
wordAt bytes at = halfAt bytes at .|. (halfAt bytes (at + 2) `shiftL` 16)
halfAt bytes at = byteAt bytes at .|. (byteAt bytes (at + 1) `shiftL` 8)
byteAt bytes at = maybe 0 fromIntegral (bytes B.!? at)

result :: Int -> Observation -> Word32
result index observation = wordAt (memory 0x301000 observation) (4 * index)

-- | An unreturned case, or @found@ of a returned one.
returned :: (Observation -> Outcome) -> Observation -> Outcome
returned found observation
  | observationRunnerStatus observation == "returned" = found observation
  | otherwise = Outcome ("stopped: " ++ observationRunnerStatus observation)

wordsText :: [(String, Word32)] -> Outcome
wordsText pairs = Outcome (unwords [name ++ "=" ++ show value | (name, value) <- pairs])

refused, missing :: Outcome
refused = Outcome "refused"
missing = Outcome "missing"

mountCheck :: Card -> (Outcome, Outcome) -> Check
mountCheck card expected = Check
  { checkName = "mount"
  , checkStock = scenario "mount" stockRegions [stockMount]
  , checkStockOutcome = returned $ \observation ->
      let record = memory records observation
          bitmap at = if exfat card then wordAt record at else 0
       in if result 0 observation /= 0 then refused else wordsText
            [ ("kind", byteAt record 0x4b), ("partition", wordAt record 0x24), ("cluster_sectors", halfAt record 0x48), ("fat_start", wordAt record 0x28)
            , ("fat_sectors", wordAt record 0x18), ("data_start", wordAt record 0x30), ("root", wordAt record 0x2c), ("root_entries", halfAt record 0x20)
            , ("clusters", wordAt record 0x34), ("bitmap_first", bitmap 0x70), ("bitmap_bytes", bitmap 0x74) ]
  , checkOwned = \(mount, _) -> scenario "mount" (ownedRequest card "" 0) [Call mount [request, page, words'] [] True]
  , checkOwnedOutcome = returned $ \observation -> case result 0 observation of
      0 -> wordsText (zip ("kind" : geometryNames) [wordAt (memory words' observation) (4 * index) | index <- [0 ..]])
      _ -> refused
  , checkExpected = expected
  , checkReason = Nothing
  }

-- | A name as stock's directory search takes it, and the directory's first cluster.
data Sought = Sought {soughtPattern :: String, soughtDirectory :: Maybe Word32}

foundText :: Word32 -> Word32 -> Word32 -> B.ByteString -> Outcome
foundText cluster size attributes bytes = Outcome (show (wordsText [("cluster", cluster), ("size", size), ("attributes", attributes)]) ++ " data=" ++ concatMap hex (B.unpack bytes))
  where hex value = drop 8 (hexWord (fromIntegral value))

fileCheck :: Card -> String -> Sought -> Maybe (Word32, Word32) -> (Outcome, Outcome) -> Maybe String -> Check
fileCheck card name sought start expected reason = Check
  { checkName = name
  , checkStock = scenario name (stockRegions ++
      [ region "search" search (filled 0x44 [(8, half fixed), (10, half 1), (12, word32le directory), (24, C.pack (soughtPattern sought))])
      , region "file" openFile (filled 0x8c [(0, word32le 1), (0x10, word32le clusterTable), (0x18, word32le 0x10000), (0x1c, word32le fileBuffer), (0x6c, word32le cluster)])
      , region "cluster-table" clusterTable (zeros 0x40), region "file-buffer" fileBuffer (zeros 0x200), region "output" output (zeros 0x1000)
      , region "status" status (zeros 4) ])
      (stockMount : Call (if exfat card then 0x707644 else 0x7044f4) [search] [] True : [Call 0x704c14 [openFile, output, size, status] [] True | size > 0])
  , checkStockOutcome = returned $ \observation ->
      let entry = B.drop 0x24 (memory search observation)
       in case (result 0 observation, result 1 observation) of
            (0, 0) | wordAt (memory status observation) 0 == 0 ->
              foundText (halfAt entry 20 `shiftL` 16 .|. halfAt entry 26) (wordAt entry 28) (byteAt entry 11 .&. 0x3f) (B.take (fromIntegral (result 2 observation)) (memory output observation))
            (0, 0x10a) -> missing
            answers -> Outcome ("status " ++ show answers)
  , checkOwned = \(_, open) -> scenario name (ownedRequest card name 0x1000) [Call open [request, page, words'] [] True]
  , checkOwnedOutcome = returned $ \observation ->
      let found = memory words' observation
       in case result 0 observation of
            0 -> foundText (wordAt found 0) (wordAt found 4) (wordAt found 8) (B.take (fromIntegral (wordAt found 12)) (memory output observation))
            3 -> missing
            code -> Outcome ("status " ++ show code)
  , checkExpected = expected
  , checkReason = reason
  }
  where
    (cluster, size) = maybe (0, 0) id start
    (fixed, directory) = case soughtDirectory sought of
      Just first -> (0, first)
      Nothing -> (if fixedRoot card then 1 else 0, geometry card "root")

geometryOf :: Card -> Outcome
geometryOf card = wordsText (("kind", kind) : cardGeometry card)
  where kind = case cardName card of "fat12" -> 0; "fat16" -> 1; "fat32" -> 2; _ -> 3

-- | The FAT32 volume on a card of 256 MiB.
smallCard :: Card -> [(Card, [Check])]
smallCard card =
  [ (small, [(mountCheck small (refused, geometryOf small)) {checkReason = Just "stock wants a root directory of fixed size on a card of 2 GiB or less"}])
  | cardName card == "fat32", let small = card {cardCapacity = 0x80000} ]

-- | The checks of an undamaged card. @contents@ holds each file's data.
checks :: Card -> M.Map Int B.ByteString -> [Check]
checks card contents = mountCheck card (geometryOutcome, geometryOutcome) : map present (cardFiles card) ++ missingChecks
  where
    geometryOutcome = geometryOf card
    present entry =
      let content = M.findWithDefault B.empty (fileIndex entry) contents
          owned = foundText (fileCluster entry) (fileSize entry) 0x20 content
          valid = fromIntegral (fileValid entry)
          (stock, reason)
            | not (exfat card) = (content, Nothing)
            | valid < B.length content = (B.take valid content <> B.replicate (B.length content - valid) 0xee, Just "stock ignores the valid length and returns the card's old bytes")
            | filePath entry == "A:/STALE.BIN" = (B.take 1024 content <> zeros (B.length content - 1024), Just "stock follows the table for a contiguous file whose table entries are not free")
            | otherwise = (content, Nothing)
       in fileCheck card (filePath entry) (soughtOf (filePath entry)) (Just (fileCluster entry, fileSize entry))
            (foundText (fileCluster entry) (fileSize entry) 0x20 stock, owned) reason
    missingChecks =
      fileCheck card "A:/DELETED.BIN" (Sought "DELETED BIN" Nothing) Nothing (missing, missing) Nothing
        : [ fileCheck card "A:/DAMAGED.BIN" (Sought "DAMAGED BIN" Nothing) Nothing (foundText 27 600 0x20 B.empty, missing) (Just "stock does not check an entry set's checksum")
          | exfat card ]
    soughtOf name = case name of
      "A:/DCIM/100_FUJI/DSCF0001.RAF" -> Sought "DSCF0001RAF" (Just 7)
      'A' : ':' : '/' : 'A' : ' ' : _ -> Sought (if exfat card then "A~******TXT" else "ALONGN~1TXT") Nothing
      _ -> let (stem, extension) = break (== '.') (drop 3 name) in Sought (take 8 (stem ++ repeat ' ') ++ drop 1 extension) Nothing

refusals :: Card -> [Check]
refusals card = [mountCheck card (refused, refused)]

