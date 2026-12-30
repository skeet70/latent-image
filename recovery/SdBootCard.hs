-- | The SD-boot card of `reports/sd-boot-ram-image.md`: an MBR with one FAT32 partition (type 0x0c) at sector 2048
-- holding `ffsys.bin` and `ffboot.bin` in its root directory, and optionally a DCIM directory of DCF folders. The format
-- is the one `mkfs.fat 4.2 -F 32 -S 512` makes on that partition with `--invariant` (volume ID 0x1234abcd, no label),
-- and the files are allocated contiguously from cluster 3 in the order given, as Linux vfat does for an ordered copy
-- onto a fresh filesystem; DCIM, its folders and their files follow the root files in that order.
-- 'renderCard' returns the card's written prefix: every sector before it is the card's content, every sector after it
-- lies in unallocated clusters, whose content no reader consults.
module SdBootCard
  ( Geometry (..), cardGeometry, partitionStart
  , CardFile (..), cardFile, DcimFolder (..), dcimFolder, renderCard
  , CardEntry (..), readCard
  , JournalSlot, slotFirstSector, slotSectorCount, readJournalSlots
  , ExclusiveFile (..), readExclusiveFile
  , JournalCard (..), readJournalCard
  , DeviceFacts (..), checkDevice
  ) where

import Control.Monad (forM, unless, when)
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import Data.Char (isAsciiLower, isAsciiUpper, isDigit, toLower, toUpper)
import Data.List (sort, sortOn)
import Data.Word (Word32, Word64, Word8)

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

-- | A DCF folder under DCIM and its JPEG files, stored in upper case with no case flags, as the camera stores them.
-- 'dcimFolder' admits a folder name of three digits 100..999 and five upper-case letters, digits or underscores, and
-- file names of four such characters, four digits 0001..9999 and the extension JPG.
data DcimFolder = DcimFolder
  { dcimFolderName :: String
  , dcimFolderFiles :: [(String, B.ByteString)]
  }

dcimFolder :: String -> [(String, B.ByteString)] -> Either String DcimFolder
dcimFolder name files = do
  unless (folderName name) (Left ("DCF folder names are NNNXXXXX with NNN in 100..999: " ++ name))
  mapM_ (\(file, _) -> unless (fileName file) (Left ("DCF file names are XXXXNNNN.JPG with NNNN in 0001..9999: " ++ file))) files
  pure (DcimFolder name files)
  where
    free c = isAsciiUpper c || isDigit c || c == '_'
    number :: String -> Int -> Int -> Bool
    number digits low high = length digits == length (show high) && all isDigit digits && read digits >= low && read digits <= high
    folderName text = length text == 8 && number (take 3 text) 100 999 && all free (drop 3 text)
    fileName text = case break (== '.') text of
      (base, ".JPG") -> length base == 8 && all free (take 4 base) && number (drop 4 base) 1 9999
      _ -> False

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

-- | A 32-byte directory entry: its 11-byte padded name, attributes, case flags, first cluster and size, stamped with
-- the time 'epochDate'.
rawEntry :: String -> Word8 -> Word8 -> Word64 -> Word64 -> B.ByteString
rawEntry name attributes flags first size = B.concat
  [ BC.pack name, B.pack [attributes, flags, 0], le16 0, le16 epochDate, le16 epochDate, le16 (first `shiftR` 16)
  , le16 0, le16 epochDate, le16 (first .&. 0xffff), le32 size ]

padRight :: Int -> String -> String
padRight n text = text ++ replicate (n - length text) ' '

directoryEntry :: CardFile -> Word64 -> B.ByteString
directoryEntry file first = rawEntry (padRight 8 (cardFileBase file) ++ padRight 3 (cardFileExtension file)) 0x20 0x18 first
  (fromIntegral (B.length (cardFileBytes file)))

-- | An upper-case 8.3 entry: a directory (size 0) or an archive file.
upperEntry :: Bool -> String -> Word64 -> Word64 -> B.ByteString
upperEntry directory name first size = case break (== '.') name of
  (base, '.' : extension) -> rawEntry (padRight 8 base ++ padRight 3 extension) attributes 0 first size
  _ -> rawEntry (padRight 11 name) attributes 0 first size
  where attributes = if directory then 0x10 else 0x20

-- | A subdirectory cluster's "." and ".." entries; ".." names cluster 0 for a parent that is the root.
dotEntries :: Word64 -> Word64 -> B.ByteString
dotEntries self parent = rawEntry (padRight 11 ".") 0x10 0 self 0 <> rawEntry (padRight 11 "..") 0x10 0 parent 0

-- | The card's written prefix with FILES in the root directory, in order, then, when FOLDERS is not empty, a DCIM
-- directory holding them. With neither it is the empty filesystem.
renderCard :: Geometry -> [CardFile] -> [DcimFolder] -> Either String B.ByteString
renderCard geometry files folders = do
  let clusterBytes = fromIntegral (geometryClusterSectors geometry) * sectorBytes
      clustersOf bytes = max 1 (ceilingDiv (fromIntegral (B.length bytes)) (fromIntegral clusterBytes))
      directories = if null folders then 0 else 1 + length folders
      dcimFiles = concatMap dcimFolderFiles folders
      clusterCounts = map (clustersOf . cardFileBytes) files ++ replicate directories 1 ++ map (clustersOf . snd) dcimFiles
      firsts = scanl (+) (rootCluster + 1) clusterCounts
      (rootFirsts, rest) = splitAt (length files) firsts
      (directoryFirsts, fileFirsts) = splitAt directories rest
      used = sum clusterCounts
      lastCluster = rootCluster + used
      names = [(cardFileBase file, cardFileExtension file) | file <- files]
      unique list = length list == length (foldr (\name seen -> if name `elem` seen then seen else name : seen) [] list)
      fits count = count * 32 <= clusterBytes
  unless (unique names) (Left "card file names repeat")
  unless (unique (map dcimFolderName folders) && all (unique . map fst . dcimFolderFiles) folders) (Left "DCIM names repeat")
  unless (fits (length files + min 1 directories)) (Left "the root directory holds one cluster of entries")
  unless (fits (2 + length folders) && all (fits . (+ 2) . length . dcimFolderFiles) folders) (Left "a DCIM directory holds one cluster of entries")
  unless (used + 1 <= geometryClusters geometry) (Left "the files exceed the partition")
  let chain first count = [if cluster == first + count - 1 then endOfChain else fromIntegral (cluster + 1) | cluster <- [first .. first + count - 1]]
      entries = [0x0ffffff8, 0x0fffffff, 0x0ffffff8] ++ concat (zipWith chain firsts clusterCounts)
      fat = padTo (fromIntegral (geometryFatSectors geometry) * sectorBytes) (B.concat (map (le32 . fromIntegral) entries))
      free = geometryClusters geometry - 1 - used
      next = if used == 0 then rootCluster else lastCluster
      info = fsInfo free next
      reserved = B.concat
        [ bootSector geometry, info, B.replicate (4 * sectorBytes) 0, bootSector geometry, info
        , B.replicate ((fromIntegral (geometryReservedSectors geometry) - 8) * sectorBytes) 0 ]
      dcimEntry = case directoryFirsts of
        dcim : _ -> [upperEntry True "DCIM" dcim 0]
        [] -> []
      root = padTo clusterBytes (B.concat (zipWith directoryEntry files rootFirsts ++ dcimEntry))
      folderFirsts = drop 1 directoryFirsts
      fileGroups = groups (map (length . dcimFolderFiles) folders) (zip dcimFiles fileFirsts)
      directoryClusters = case directoryFirsts of
        dcim : _ ->
          padTo clusterBytes (dotEntries dcim 0 <> B.concat (zipWith (\folder first -> upperEntry True (dcimFolderName folder) first 0) folders folderFirsts))
          : [ padTo clusterBytes (dotEntries first dcim <> B.concat [upperEntry False name at (fromIntegral (B.length bytes)) | ((name, bytes), at) <- group])
            | (first, group) <- zip folderFirsts fileGroups ]
        [] -> []
      clusters = root : [padTo (fromIntegral count * clusterBytes) (cardFileBytes file) | (file, count) <- zip files clusterCounts]
        ++ directoryClusters
        ++ [padTo (fromIntegral count * clusterBytes) bytes | ((_, bytes), count) <- zip dcimFiles (drop (length files + directories) clusterCounts)]
      partitionGap = B.replicate ((fromIntegral partitionStart - 1) * sectorBytes) 0
  pure (B.concat ([masterBootRecord geometry, partitionGap, reserved, fat, fat] ++ clusters))
  where
    groups [] _ = []
    groups (count : counts) items = let (group, rest) = splitAt count items in group : groups counts rest

-- | A directory entry read back: its path from the root ("DCIM/116_FUJI/DSCF6050.JPG") with the stored case flags
-- applied, and its bytes (empty for a directory).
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

-- | Every entry of BYTES, a card or its prefix, depth first with each directory before its contents: an MBR whose
-- only partition is FAT32 (type 0x0b or 0x0c), a boot sector whose backup at sector 6 equals it, two equal FATs, and
-- chains that hold exactly each file's size.
readCard :: B.ByteString -> Either String [CardEntry]
readCard bytes = map fst . snd <$> readCardLayout bytes

data CardLayout = CardLayout
  { layoutDataSector :: Word64
  , layoutClusterSectors :: Word64
  , layoutFatSector :: Word64
  , layoutFat :: B.ByteString
  , layoutRoot :: [Word64]
  , layoutPartition :: Word64
  , layoutCardEnd :: Word64
  , layoutBootSector :: B.ByteString
  }

readCardLayout :: B.ByteString -> Either String (CardLayout, [(CardEntry, [Word64])])
readCardLayout bytes = do
  mbr <- slice bytes 0 sectorBytes
  unless (B.drop 0x1fe mbr == B.pack [0x55, 0xaa]) (Left "the MBR lacks its 0x55aa signature")
  unless (B.index mbr 0x1c2 `elem` [0x0b, 0x0c]) (Left "the first partition is not FAT32 (type 0x0b or 0x0c)")
  unless (B.all (== 0) (B.take 48 (B.drop 0x1ce mbr))) (Left "the MBR lists more than one partition")
  let partition = word32At mbr 0x1c6
      start = fromIntegral partition * sectorBytes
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
          && total <= partitionSectors && reserved >= 8 && reserved + fats * fatSectors < total)
    (Left "the boot sector is not a FAT32 BPB with 512-byte sectors and two FATs")
  let fatBytes = fromIntegral fatSectors * sectorBytes
      fatStart = start + fromIntegral reserved * sectorBytes
      dataStart = fatStart + 2 * fatBytes
      clusterBytes = fromIntegral clusterSectors * sectorBytes
      clusters = (total - reserved - fats * fatSectors) `div` clusterSectors
  unless (clusters + 2 <= fatSectors * 128) (Left "the FAT cannot describe the data clusters")
  fat <- slice bytes fatStart fatBytes
  second <- slice bytes (fatStart + fatBytes) fatBytes
  unless (fat == second) (Left "the two FATs differ")
  let entry cluster = word32At fat (4 * fromIntegral cluster) .&. 0x0fffffff
      inRange cluster = cluster >= 2 && cluster < clusters + 2
      walk cluster remaining
        | not (inRange cluster) = Left ("a chain leaves the data clusters at " ++ show cluster)
        | remaining == (1 :: Word64) = if entry cluster >= 0x0ffffff8 then Right [cluster] else Left ("a chain runs past its size at " ++ show cluster)
        | otherwise = (cluster :) <$> walk (entry cluster) (remaining - 1)
      chainBytes chain =
        B.concat <$> mapM (\cluster -> slice bytes (dataStart + fromIntegral (cluster - 2) * clusterBytes) clusterBytes) chain
      directoryClusters cluster seen
        | cluster `elem` seen = Left "a directory chain loops"
        | not (inRange cluster) = Left "a directory chain leaves the data clusters"
        | entry cluster >= 0x0ffffff8 = Right (reverse (cluster : seen))
        | otherwise = directoryClusters (entry cluster) (cluster : seen)
      readDirectory path first chain enclosing = do
        when (first `elem` enclosing) (Left ("the directory " ++ path ++ " repeats an enclosing directory"))
        directory <- chainBytes chain
        let records = takeWhile ((/= 0) . B.head) [B.take 32 (B.drop at directory) | at <- [0, 32 .. B.length directory - 32]]
            live = [record | record <- records, B.head record /= 0xe5, B.head record /= 0x2e, B.index record 11 .&. 0x0f /= 0x0f, B.index record 11 .&. 0x08 == 0]
        concat <$> forM live (\record -> do
          let attributes = B.index record 11
              flags = B.index record 12
              directoryFlag = attributes .&. 0x10 /= 0
              firstCluster = (word16At record 20 `shiftL` 16) .|. word16At record 26
              size = word32At record 28
              cased lower part = (if lower then map toLower else id) (trimRight (BC.unpack part))
              base = cased (flags .&. 0x08 /= 0) (B.take 8 record)
              extension = cased (flags .&. 0x10 /= 0) (B.take 3 (B.drop 8 record))
              name = path ++ (if null extension then base else base ++ "." ++ extension)
          if directoryFlag
            then do
              when (firstCluster == 0) (Left (name ++ " is a directory with no first cluster"))
              childChain <- directoryClusters firstCluster []
              ((CardEntry name True B.empty, childChain) :)
                <$> readDirectory (name ++ "/") firstCluster childChain (first : enclosing)
            else do
              fileChain <- if size == 0 then pure [] else do
                when (firstCluster == 0) (Left (name ++ " has a size but no first cluster"))
                walk firstCluster (ceilingDiv size (fromIntegral clusterBytes))
              contents <- B.take (fromIntegral size) <$> chainBytes fileChain
              pure [(CardEntry name False contents, fileChain)])
  rootChain <- directoryClusters root []
  entries <- readDirectory "" root rootChain []
  pure (CardLayout (fromIntegral (dataStart `div` sectorBytes)) clusterSectors (partition + reserved) fat rootChain
    partition (partition + partitionSectors) boot, entries)
  where trimRight = reverse . dropWhile (== ' ') . reverse

data JournalSlot = JournalSlot { slotFirstSector :: Word64, slotSectorCount :: Word64 } deriving (Eq, Show)

-- | Two exclusive allocation units of the fixed-length root file xm1trace.bin on a prepared card image.
readJournalSlots :: B.ByteString -> Either String (JournalSlot, JournalSlot)
readJournalSlots bytes = journalSlots <$> readJournalCard bytes

data JournalCard = JournalCard
  { journalSlots :: (JournalSlot, JournalSlot)
  , journalPartition :: Word64
  , journalCardEnd :: Word64
  , journalBootSector :: B.ByteString
  , journalContents :: B.ByteString
  }

readJournalCard :: B.ByteString -> Either String JournalCard
readJournalCard bytes = do
  (layout, file) <- exclusiveFile "xm1trace.bin" bytes
  pure (JournalCard (exclusiveUnits file) (layoutPartition layout) (layoutCardEnd layout) (layoutBootSector layout) (exclusiveContents file))

-- | A root file of exactly two allocation units on a card where no two files share one.
data ExclusiveFile = ExclusiveFile
  { exclusiveUnits :: (JournalSlot, JournalSlot)
  , exclusiveContents :: B.ByteString
  , exclusiveClusters :: (Word64, Word64)
  , exclusiveFatSector :: Word64
  -- | The directory sector that names the file, and the entry's position in it.
  , exclusiveEntry :: (Word64, Word64)
  } deriving (Eq, Show)

readExclusiveFile :: String -> B.ByteString -> Either String ExclusiveFile
readExclusiveFile name bytes = snd <$> exclusiveFile name bytes

exclusiveFile :: String -> B.ByteString -> Either String (CardLayout, ExclusiveFile)
exclusiveFile name bytes = do
  (layout, entries) <- readCardLayout bytes
  let sectors = layoutClusterSectors layout
      first = layoutDataSector layout
      size = 2 * fromIntegral sectors * sectorBytes
      fat = layoutFat layout
      claimed = sort (layoutRoot layout ++ concatMap snd entries)
      free lo hi = B.all (== 0) (B.take (4 * fromIntegral (hi - lo)) (B.drop (4 * fromIntegral lo) fat))
      check next [] = unless (free next (fromIntegral (B.length fat `div` 4))) (Left "the FAT has unclaimed allocation")
      check next (cluster : rest) = do
        unless (cluster >= next) (Left "card allocations overlap")
        unless (free next cluster) (Left "the FAT has unclaimed allocation")
        check (cluster + 1) rest
      slot cluster = JournalSlot (first + (cluster - 2) * sectors) sectors
      names cluster (at, index) =
        let record = B.drop (fromIntegral at * sectorBytes + 32 * fromIntegral index) bytes
        in B.head record `notElem` [0, 0xe5] && B.index record 11 .&. 0x18 == 0
          && (word16At record 20 `shiftL` 16) .|. word16At record 26 == cluster
      positions = [(at, index) | cluster <- layoutRoot layout, let unit = slotFirstSector (slot cluster)
        , at <- [unit .. unit + sectors - 1], index <- [0 .. 15]]
  check 2 claimed
  unless (first `mod` sectors == 0) (Left "journal slots do not start on allocation-unit boundaries")
  case filter ((== name) . map toLower . entryName . fst) entries of
    [(entry, [a, b])] | not (entryDirectory entry) && B.length (entryBytes entry) == size
      , [position] <- filter (names a) positions ->
      Right (layout, ExclusiveFile (slot a, slot b) (entryBytes entry) (a, b) (layoutFatSector layout) position)
    _ -> Left (name ++ " must own exactly two complete allocation units")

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
