-- | The SD-boot card of `reports/sd-boot-ram-image.md`: an MBR with one FAT32 partition (type 0x0c) at sector 2048
-- holding `ffsys.bin` and `ffboot.bin` in its root directory. The format is the one `mkfs.fat 4.2 -F 32 -S 512` makes
-- on that partition with `--invariant` (volume ID 0x1234abcd, no label), and the files are allocated contiguously
-- from cluster 3 in the order given, as Linux vfat does for an ordered copy onto a fresh filesystem.
-- 'renderCard' returns the card's written prefix: every sector before it is the card's content, every sector after it
-- lies in unallocated clusters, whose content no reader consults.
module SdBootCard
  ( Geometry (..), cardGeometry, partitionStart
  , CardFile (..), cardFile, renderCard
  , CardEntry (..), readCard
  , DeviceFacts (..), checkDevice
  ) where

import Control.Monad (forM, unless, when)
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import Data.Char (isAsciiLower, isDigit, toLower, toUpper)
import Data.List (sortOn)
import Data.Word (Word32, Word64)

sectorBytes :: Int
sectorBytes = 512

-- | The partition's first sector, as `sfdisk` places `start=2048`.
partitionStart :: Word64
partitionStart = 2048

-- | dosfstools' geometry when the target reports none and the partition exceeds 128*63*1024 sectors (LBA-assist).
heads, sectorsPerTrack :: Word64
heads = 255
sectorsPerTrack = 63

volumeId, diskSignature :: Word32
volumeId = 0x1234abcd
diskSignature = 0x1234abcd

fatCount, rootCluster :: Word64
fatCount = 2
rootCluster = 2

endOfChain :: Word32
endOfChain = 0x0fffffff

data Geometry = Geometry
  { geometryCardSectors :: Word64
  , geometryPartitionSectors :: Word64
  -- | The filesystem's sectors: the partition rounded down to whole tracks.
  , geometryFilesystemSectors :: Word64
  , geometryClusterSectors :: Word64
  , geometryReservedSectors :: Word64
  , geometryFatSectors :: Word64
  , geometryClusters :: Word64
  } deriving (Eq, Show)

ceilingDiv :: Word64 -> Word64 -> Word64
ceilingDiv a b = (a + b - 1) `div` b

-- | mkfs.fat 4.2's `establish_params` and `setup_tables` for `-F 32 -S 512` with two FATs and its default alignment,
-- on the partition from 'partitionStart' to the card's end.
cardGeometry :: Word64 -> Either String Geometry
cardGeometry card = do
  unless (card > partitionStart + 8192) (Left "the card is too small for the SD-boot partition")
  let partition = card - partitionStart
      filesystem = partition `div` sectorsPerTrack * sectorsPerTrack
      initial
        | partition > 32*1024*1024*2 = 64
        | partition > 16*1024*1024*2 = 32
        | partition > 8*1024*1024*2 = 16
        | partition > 260*1024*2 = 8
        | otherwise = 1
      align value cluster = (value + cluster - 1) `div` cluster * cluster
      attempt cluster
        | cluster > 128 = Left "no cluster size gives the partition a FAT32 layout"
        | count == 0 || count > maxClusters = attempt (cluster * 2)
        | otherwise = Right (Geometry card partition filesystem cluster (align 32 cluster) fat count)
        where
          fatData = filesystem - align 32 cluster
          guess = (fatData * 512 + fatCount * 8) `div` (cluster * 512 + fatCount * 4)
          fat = align (ceilingDiv ((guess + 2) * 4) 512) cluster
          count = (fatData - fatCount * fat) `div` cluster
          maxClusters = min (fat * 512 `div` 4) (2 ^ (28 :: Int) - 16)
  geometry <- attempt initial
  unless (geometryClusters geometry >= 65525) (Left "the partition holds too few clusters for FAT32")
  pure geometry

-- | A root-directory file: its 8.3 name in upper case and its bytes. 'cardFile' admits lower-case names only, stored
-- with the lower-case base and extension flags as Linux vfat stores them.
data CardFile = CardFile
  { cardFileBase :: String
  , cardFileExtension :: String
  , cardFileBytes :: B.ByteString
  }

cardFile :: String -> B.ByteString -> Either String CardFile
cardFile name bytes = case break (== '.') name of
  (base, '.' : extension)
    | valid 8 base && valid 3 extension -> Right (CardFile (map toUpper base) (map toUpper extension) bytes)
  _ -> Left ("card file names are lower-case 8.3 names: " ++ name)
  where valid limit part = not (null part) && length part <= limit && all (\c -> isAsciiLower c || isDigit c) part

le16 :: Word64 -> B.ByteString
le16 value = B.pack [fromIntegral (value `shiftR` (8*i)) | i <- [0, 1 :: Int]]

le32 :: Word64 -> B.ByteString
le32 value = B.pack [fromIntegral (value `shiftR` (8*i)) | i <- [0 .. 3 :: Int]]

padTo :: Int -> B.ByteString -> B.ByteString
padTo size bytes = bytes <> B.replicate (size - B.length bytes) 0

sector :: [(Int, B.ByteString)] -> B.ByteString
sector fields = B.concat (go 0 (sortOn fst fields))
  where
    go at [] = [B.replicate (sectorBytes - at) 0]
    go at ((offset, bytes) : rest) = B.replicate (offset - at) 0 : bytes : go (offset + B.length bytes) rest

-- | The partition entry's CHS address under 'heads' and 'sectorsPerTrack', saturating as sfdisk does.
chs :: Word64 -> B.ByteString
chs lba
  | cylinder > 1023 = B.pack [254, 0xff, 0xff]
  | otherwise = B.pack [fromIntegral headNumber, fromIntegral (sectorNumber .|. ((cylinder `shiftR` 8) `shiftL` 6)), fromIntegral (cylinder .&. 0xff)]
  where
    cylinder = lba `div` (heads * sectorsPerTrack)
    headNumber = lba `div` sectorsPerTrack `mod` heads
    sectorNumber = lba `mod` sectorsPerTrack + 1

masterBootRecord :: Geometry -> B.ByteString
masterBootRecord geometry = sector
  [ (0x1b8, le32 (fromIntegral diskSignature))
  , (0x1be, B.concat [B.singleton 0, chs partitionStart, B.singleton 0x0c, chs (geometryCardSectors geometry - 1)
      , le32 partitionStart, le32 (geometryPartitionSectors geometry)])
  , (0x1fe, B.pack [0x55, 0xaa]) ]

bootCode :: B.ByteString
bootCode = B.pack [0x0e,0x1f,0xbe,0x77,0x7c,0xac,0x22,0xc0,0x74,0x0b,0x56,0xb4,0x0e,0xbb,0x07,0x00,0xcd,0x10,0x5e,0xeb,0xf0,0x32,0xe4,0xcd,0x16,0xcd,0x19,0xeb,0xfe]
  <> BC.pack "This is not a bootable disk.  Please insert a bootable floppy and\r\npress any key to try again ... \r\n"

bootSector :: Geometry -> B.ByteString
bootSector geometry = sector
  [ (0x00, B.pack [0xeb, 0x58, 0x90] <> BC.pack "mkfs.fat")
  , (0x0b, le16 512), (0x0d, B.singleton (fromIntegral (geometryClusterSectors geometry)))
  , (0x0e, le16 (geometryReservedSectors geometry)), (0x10, B.singleton (fromIntegral fatCount))
  , (0x15, B.singleton 0xf8), (0x18, le16 sectorsPerTrack), (0x1a, le16 heads), (0x1c, le32 partitionStart)
  , (0x20, le32 (geometryFilesystemSectors geometry)), (0x24, le32 (geometryFatSectors geometry))
  , (0x2c, le32 rootCluster), (0x30, le16 1), (0x32, le16 6)
  , (0x40, B.pack [0x80, 0, 0x29]), (0x43, le32 (fromIntegral volumeId)), (0x47, BC.pack "NO NAME    FAT32   ")
  , (0x5a, bootCode), (0x1fe, B.pack [0x55, 0xaa]) ]

fsInfo :: Word64 -> Word64 -> B.ByteString
fsInfo free next = sector
  [ (0, BC.pack "RRaA"), (0x1e4, BC.pack "rrAa"), (0x1e8, le32 free), (0x1ec, le32 next), (0x1fe, B.pack [0x55, 0xaa]) ]

-- | 1980-01-01 00:00:00, the timestamp `mkfs.fat --invariant` uses.
epochDate :: Word64
epochDate = 0x0021

directoryEntry :: CardFile -> Word64 -> B.ByteString
directoryEntry file first = B.concat
  [ BC.pack (padRight 8 (cardFileBase file) ++ padRight 3 (cardFileExtension file))
  , B.pack [0x20, 0x18, 0], le16 0, le16 epochDate, le16 epochDate, le16 (first `shiftR` 16)
  , le16 0, le16 epochDate, le16 (first .&. 0xffff), le32 (fromIntegral (B.length (cardFileBytes file))) ]
  where padRight n text = text ++ replicate (n - length text) ' '

-- | The card's written prefix with FILES in the root directory, in order. With no files it is the empty filesystem.
renderCard :: Geometry -> [CardFile] -> Either String B.ByteString
renderCard geometry files = do
  let clusterBytes = fromIntegral (geometryClusterSectors geometry) * sectorBytes
      clusterCounts = [max 1 (ceilingDiv (fromIntegral (B.length (cardFileBytes file))) (fromIntegral clusterBytes)) | file <- files]
      firsts = scanl (+) (rootCluster + 1) clusterCounts
      used = sum clusterCounts
      lastCluster = rootCluster + used
      names = [(cardFileBase file, cardFileExtension file) | file <- files]
  unless (length names == length (foldr (\name seen -> if name `elem` seen then seen else name : seen) [] names))
    (Left "card file names repeat")
  unless (length files * 32 <= clusterBytes) (Left "the root directory holds one cluster of entries")
  unless (used + 1 <= geometryClusters geometry) (Left "the files exceed the partition")
  let chain first count = [if cluster == first + count - 1 then endOfChain else fromIntegral (cluster + 1) | cluster <- [first .. first + count - 1]]
      entries = [0x0ffffff8, 0x0fffffff, 0x0ffffff8] ++ concat (zipWith chain firsts clusterCounts)
      fat = padTo (fromIntegral (geometryFatSectors geometry) * sectorBytes) (B.concat (map (le32 . fromIntegral) entries))
      free = geometryClusters geometry - 1 - used
      next = if null files then rootCluster else lastCluster
      info = fsInfo free next
      reserved = B.concat
        [ bootSector geometry, info, B.replicate (4 * sectorBytes) 0, bootSector geometry, info
        , B.replicate ((fromIntegral (geometryReservedSectors geometry) - 8) * sectorBytes) 0 ]
      root = padTo clusterBytes (B.concat (zipWith directoryEntry files firsts))
      clusters = root : [padTo (fromIntegral count * clusterBytes) (cardFileBytes file) | (file, count) <- zip files clusterCounts]
      partitionGap = B.replicate ((fromIntegral partitionStart - 1) * sectorBytes) 0
  pure (B.concat ([masterBootRecord geometry, partitionGap, reserved, fat, fat] ++ clusters))

-- | A root-directory entry read back: its name with the stored case flags applied, and its bytes (empty for a
-- directory).
data CardEntry = CardEntry
  { entryName :: String
  , entryDirectory :: Bool
  , entryBytes :: B.ByteString
  } deriving (Eq, Show)

word16At :: B.ByteString -> Int -> Word64
word16At bytes at = sum [fromIntegral (B.index bytes (at + i)) `shiftL` (8*i) | i <- [0, 1]]

word32At :: B.ByteString -> Int -> Word64
word32At bytes at = sum [fromIntegral (B.index bytes (at + i)) `shiftL` (8*i) | i <- [0 .. 3]]

slice :: B.ByteString -> Int -> Int -> Either String B.ByteString
slice bytes at count
  | at < 0 || count < 0 || at + count > B.length bytes = Left ("the card bytes end before offset " ++ show (at + count))
  | otherwise = Right (B.take count (B.drop at bytes))

-- | The root directory of BYTES, a card or its prefix: an MBR whose only partition is FAT32 (type 0x0b or 0x0c), a
-- boot sector whose backup at sector 6 equals it, two equal FATs, and chains that hold exactly each file's size.
readCard :: B.ByteString -> Either String [CardEntry]
readCard bytes = do
  mbr <- slice bytes 0 sectorBytes
  unless (B.drop 0x1fe mbr == B.pack [0x55, 0xaa]) (Left "the MBR lacks its 0x55aa signature")
  unless (B.index mbr 0x1c2 `elem` [0x0b, 0x0c]) (Left "the first partition is not FAT32 (type 0x0b or 0x0c)")
  unless (B.all (== 0) (B.take 48 (B.drop 0x1ce mbr))) (Left "the MBR lists more than one partition")
  let start = fromIntegral (word32At mbr 0x1c6) * sectorBytes
      partitionSectors = word32At mbr 0x1ca
  boot <- slice bytes start sectorBytes
  backup <- slice bytes (start + 6 * sectorBytes) sectorBytes
  unless (B.drop 0x1fe boot == B.pack [0x55, 0xaa]) (Left "the boot sector lacks its 0x55aa signature")
  unless (backup == boot) (Left "the backup boot sector differs from the boot sector")
  let clusterSectors = fromIntegral (B.index boot 0x0d) :: Word64
      reserved = word16At boot 0x0e
      fats = fromIntegral (B.index boot 0x10) :: Word64
      total = word32At boot 0x20
      fatSectors = word32At boot 0x24
      root = word32At boot 0x2c
  unless (word16At boot 0x0b == 512 && clusterSectors `elem` [1, 2, 4, 8, 16, 32, 64, 128] && fats == 2
          && word16At boot 0x11 == 0 && word16At boot 0x13 == 0 && word16At boot 0x16 == 0 && fatSectors > 0
          && total <= partitionSectors && reserved >= 2)
    (Left "the boot sector is not a FAT32 BPB with 512-byte sectors and two FATs")
  let fatBytes = fromIntegral fatSectors * sectorBytes
      fatStart = start + fromIntegral reserved * sectorBytes
      dataStart = fatStart + 2 * fatBytes
      clusterBytes = fromIntegral clusterSectors * sectorBytes
      clusters = (total - reserved - fats * fatSectors) `div` clusterSectors
  fat <- slice bytes fatStart fatBytes
  second <- slice bytes (fatStart + fatBytes) fatBytes
  unless (fat == second) (Left "the two FATs differ")
  let entry cluster = word32At fat (4 * fromIntegral cluster) .&. 0x0fffffff
      inRange cluster = cluster >= 2 && cluster < clusters + 2
      walk cluster remaining
        | not (inRange cluster) = Left ("a chain leaves the data clusters at " ++ show cluster)
        | remaining == (1 :: Word64) = if entry cluster >= 0x0ffffff8 then Right [cluster] else Left ("a chain runs past its size at " ++ show cluster)
        | otherwise = (cluster :) <$> walk (entry cluster) (remaining - 1)
      chainBytes first count = do
        chain <- walk first count
        B.concat <$> mapM (\cluster -> slice bytes (dataStart + fromIntegral (cluster - 2) * clusterBytes) clusterBytes) chain
      directoryClusters cluster seen
        | cluster `elem` seen = Left "the root directory chain loops"
        | not (inRange cluster) = Left "the root directory chain leaves the data clusters"
        | entry cluster >= 0x0ffffff8 = Right (reverse (cluster : seen))
        | otherwise = directoryClusters (entry cluster) (cluster : seen)
  rootChain <- directoryClusters root []
  directory <- B.concat <$> mapM (\cluster -> slice bytes (dataStart + fromIntegral (cluster - 2) * clusterBytes) clusterBytes) rootChain
  let records = takeWhile ((/= 0) . B.head) [B.take 32 (B.drop at directory) | at <- [0, 32 .. B.length directory - 32]]
      live = [record | record <- records, B.head record /= 0xe5, B.index record 11 .&. 0x0f /= 0x0f, B.index record 11 .&. 0x08 == 0]
  forM live $ \record -> do
    let attributes = B.index record 11
        flags = B.index record 12
        directoryFlag = attributes .&. 0x10 /= 0
        first = (word16At record 20 `shiftL` 16) .|. word16At record 26
        size = word32At record 28
        cased lower part = (if lower then map toLower else id) (trimRight (BC.unpack part))
        base = cased (flags .&. 0x08 /= 0) (B.take 8 record)
        extension = cased (flags .&. 0x10 /= 0) (B.take 3 (B.drop 8 record))
        name = if null extension then base else base ++ "." ++ extension
    contents <- if directoryFlag || size == 0 then pure B.empty else do
      when (first == 0) (Left (name ++ " has a size but no first cluster"))
      B.take (fromIntegral size) <$> chainBytes first (ceilingDiv size (fromIntegral clusterBytes))
    pure (CardEntry name directoryFlag contents)
  where trimRight = reverse . dropWhile (== ' ') . reverse

-- | What the host reports for the device a by-id path resolves to.
data DeviceFacts = DeviceFacts
  { deviceResolved :: FilePath
  , deviceRemovable :: Bool
  , deviceSectors :: Word64
  , deviceLogicalBlock :: Word64
  , deviceMounted :: Bool
  } deriving (Eq, Show)

-- | The guards of the SD1/SD2 card preparation: a whole `/dev/sdX` disk, removable, of exactly the expected size,
-- with 512-byte logical blocks and nothing mounted from it.
checkDevice :: Word64 -> DeviceFacts -> Either String ()
checkDevice expected facts = do
  case deviceResolved facts of
    '/' : 'd' : 'e' : 'v' : '/' : 's' : 'd' : [letter] | isAsciiLower letter -> pure ()
    other -> Left ("STOP unexpected device " ++ other)
  unless (deviceRemovable facts) (Left ("STOP " ++ deviceResolved facts ++ " not removable"))
  unless (deviceSectors facts == expected) (Left ("STOP " ++ deviceResolved facts ++ " size differs"))
  unless (deviceLogicalBlock facts == 512) (Left "STOP sector size")
  when (deviceMounted facts) (Left ("STOP " ++ deviceResolved facts ++ " is mounted"))
