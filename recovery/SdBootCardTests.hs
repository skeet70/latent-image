-- | The SD-boot card on image files: the layout mkfs.fat 4.2 makes for the 8 GB reader card, the read-back of the
-- written files and DCIM folders, the boot ROM model's FAT mount and file reads (`BootCard.mountRom`) over the whole
-- card, refusals of damaged cards and bad names, and the device guards.
module Main where

import BootCard (BootFile (..), mountRom, readRomFile)
import Control.Monad (unless, when)
import Data.Bits (complement)
import qualified Data.ByteString as B
import qualified Data.ByteString.Unsafe as BU
import Foreign.C.Types (CInt (..), CSize (..))
import Foreign.Ptr (Ptr, castPtr, intPtrToPtr, nullPtr)
import qualified FujiAF.Host as H
import SdBootCard
import SettingsCard (SettingsPlace (..), emptySlot, readSettingsPlace, renderSettingsCard)
import System.Environment (getEnv)
import System.FilePath ((</>))
import System.IO (IOMode (ReadWriteMode), hSetFileSize, withBinaryFile)
import System.Posix.IO (OpenMode (ReadOnly), closeFd, defaultFileFlags, openFd)
import System.Posix.Types (COff (..), Fd (..))

foreign import ccall unsafe "sys/mman.h mmap"
  c_mmap :: Ptr () -> CSize -> CInt -> CInt -> CInt -> COff -> IO (Ptr ())

-- | The whole file as one read-only private mapping, never unmapped: the sparse 7.7 GB card costs only the pages
-- read.
mapped :: FilePath -> Int -> IO B.ByteString
mapped path bytes = do
  Fd descriptor <- openFd path ReadOnly defaultFileFlags
  base <- c_mmap nullPtr (fromIntegral bytes) 1 2 descriptor 0
  closeFd (Fd descriptor)
  when (base == intPtrToPtr (-1)) (ioError (userError ("mmap " ++ path)))
  BU.unsafePackCStringLen (castPtr base, bytes)

expect :: String -> Bool -> IO ()
expect name ok = unless ok (ioError (userError ("failed: " ++ name)))

isLeft :: Either a b -> Bool
isLeft = either (const True) (const False)

-- | The F3/SD1/SD2 reader card: 15,126,528 sectors of 512 bytes.
readerCard :: Integer
readerCard = 15126528

flipAt :: Int -> B.ByteString -> B.ByteString
flipAt at bytes = B.take at bytes <> B.singleton (complement (B.index bytes at)) <> B.drop (at + 1) bytes

main :: IO ()
main = do
  directory <- getEnv "TEST_TMPDIR"
  geometry <- either (ioError . userError) pure (cardGeometry (fromIntegral readerCard))
  -- mkfs.fat 4.2 -F 32 -S 512 -h 2048 --invariant on a 15,124,480-sector file reports 255 heads, 63 sectors per
  -- track, 15,124,473 sectors, 8 sectors per cluster, 32 reserved sectors, FAT size 14,744 and 1,886,869 clusters.
  expect "the reader card's layout is mkfs.fat's" (geometry == Geometry 15126528 15124480 15124473 8 32 14744 1886869)
  empty <- either (ioError . userError) pure (renderCard geometry [] [])
  -- SHA-256 of that file's first 29,528 sectors: reserved sectors, both FATs and the root directory cluster.
  formatted <- H.sha256 (B.drop (2048 * 512) empty)
  expect "the empty filesystem equals mkfs.fat --invariant's" (formatted == "4885a9dc155576c302d8d71077d595da1f2e923c05229efbccdcdf26eb2b71a4")
  let boot = B.pack [fromIntegral (i * 7 + i `div` 251) | i <- [0 .. 100000 :: Int]]
      system = B.pack [fromIntegral (255 - i `mod` 256) | i <- [0 .. 1023 :: Int]]
  files <- either (ioError . userError) pure (sequence [cardFile "ffsys.bin" system, cardFile "ffboot.bin" boot])
  card <- either (ioError . userError) pure (renderCard geometry files [])
  expect "the prefix ends with ffboot.bin's last cluster" (B.length card == (2048 + 29520 + 8 * (1 + 1 + 25)) * 512)
  expect "the MBR's one partition is FAT32 LBA at 2048 to the card's end"
    (B.index card 0x1c2 == 0x0c && B.take 8 (B.drop 0x1c6 card) == B.pack [0, 8, 0, 0, 0x00, 0xc8, 0xe6, 0])
  let expected = [CardEntry "ffsys.bin" False system, CardEntry "ffboot.bin" False boot]
  expect "the root directory holds the two files in order" (readCard card == Right expected)
  let path = directory </> "card.img"
  B.writeFile path card
  withBinaryFile path ReadWriteMode (`hSetFileSize` (readerCard * 512))
  whole <- mapped path (fromIntegral readerCard * 512)
  expect "a whole-card image file reads back the same files" (readCard whole == Right expected)
  let rom = do
        volume <- mountRom whole
        (,) <$> readRomFile whole volume SystemConfig <*> readRomFile whole volume BootPayload
  expect "the boot ROM model mounts the whole card and reads both files" (rom == Right (system, boot))
  let partition = 2048 * 512
      fat = partition + 32 * 512
      secondFat = fat + 14744 * 512
  expect "a differing second FAT is refused" (isLeft (readCard (flipAt (secondFat + 16) card)))
  expect "a differing backup boot sector is refused" (isLeft (readCard (flipAt (partition + 6 * 512 + 0x43) card)))
  let cut = B.take (B.length card - 4096) card
  expect "a card that ends inside ffboot.bin is refused" (isLeft (readCard cut))
  let endChainAt at bytes = B.take at bytes <> B.pack [0xff, 0xff, 0xff, 0x0f] <> B.drop (at + 4) bytes
      shortened = endChainAt (secondFat + 4 * 4) (endChainAt (fat + 4 * 4) card)
  expect "a chain shorter than its file is refused" (isLeft (readCard shortened))
  expect "upper-case and long names are refused" (isLeft (cardFile "FFBOOT.BIN" boot) && isLeft (cardFile "ffbootimage.bin" boot))
  expect "a repeated name is refused" (isLeft (renderCard geometry (files ++ take 1 files) []))
  let jpeg seed = B.pack [fromIntegral (i * seed + i `div` 509) | i <- [0 .. 9000 :: Int]]
  folder <- either (ioError . userError) pure (dcimFolder "116_FUJI" [("DSCF6051.JPG", jpeg 3), ("DSCF6052.JPG", jpeg 5)])
  dcim <- either (ioError . userError) pure (renderCard geometry files [folder])
  expect "the DCIM card reads back the boot files, DCIM, the folder and its files in order"
    (readCard dcim == Right (expected ++ [CardEntry "DCIM" True B.empty, CardEntry "DCIM/116_FUJI" True B.empty
      , CardEntry "DCIM/116_FUJI/DSCF6051.JPG" False (jpeg 3), CardEntry "DCIM/116_FUJI/DSCF6052.JPG" False (jpeg 5)]))
  let bootClusters = B.length card - 26 * 4096
  expect "DCIM leaves ffsys.bin and ffboot.bin in the clusters they hold without it"
    (B.take (26 * 4096) (B.drop bootClusters dcim) == B.drop bootClusters card)
  let dcimPath = directory </> "dcim.img"
  B.writeFile dcimPath dcim
  withBinaryFile dcimPath ReadWriteMode (`hSetFileSize` (readerCard * 512))
  dcimWhole <- mapped dcimPath (fromIntegral readerCard * 512)
  let dcimRom = do
        volume <- mountRom dcimWhole
        (,) <$> readRomFile dcimWhole volume SystemConfig <*> readRomFile dcimWhole volume BootPayload
  expect "the boot ROM model reads both files from the DCIM card" (dcimRom == Right (system, boot))
  expect "folder and file names outside DCF's are refused"
    (all isLeft [ dcimFolder "099_FUJI" [], dcimFolder "116_fuji" [], dcimFolder "116FUJI" []
                , dcimFolder "116_FUJI" [("DSCF0000.JPG", B.empty)], dcimFolder "116_FUJI" [("DSCF6052.RAF", B.empty)]
                , dcimFolder "116_FUJI" [("dscf6052.JPG", B.empty)] ])
  expect "a file repeated in a folder is refused" (isLeft (renderCard geometry files [folder {dcimFolderFiles = take 1 (dcimFolderFiles folder) ++ dcimFolderFiles folder}]))
  let slotA = B.replicate 4096 0xa1
      slotB = B.replicate 4096 0xb2
      journal contents = do
        traceFile <- cardFile "xm1trace.bin" contents
        renderCard geometry (files ++ [traceFile]) [folder]
  journalCard <- either (ioError . userError) pure (journal (slotA <> slotB))
  (firstSlot, secondSlot) <- either (ioError . userError) pure (readJournalSlots journalCard)
  let sectorRead slot = B.take (fromIntegral (slotSectorCount slot) * 512)
        (B.drop (fromIntegral (slotFirstSector slot) * 512) journalCard)
  expect "the two reserved units locate the independent seed markers in the image"
    (slotSectorCount firstSlot == 8 && slotSectorCount secondSlot == 8
      && slotFirstSector firstSlot + slotSectorCount firstSlot <= slotFirstSector secondSlot
      && sectorRead firstSlot == slotA && sectorRead secondSlot == slotB)
  let root = secondFat + 14744 * 512
      traceEntry = B.take 32 (B.drop (root + 64) journalCard)
      aliasEntry = B.pack [65,76,73,65,83,32,32,32,66,73,78] <> B.drop 11 traceEntry
      alias = B.take (root + 128) journalCard <> aliasEntry <> B.drop (root + 160) journalCard
      orphan = endChainAt (secondFat + 1000 * 4) (endChainAt (fat + 1000 * 4) journalCard)
  expect "an alias sharing both valid journal units is refused" (isLeft (readJournalSlots alias))
  expect "an unclaimed allocation in both identical FATs is refused" (isLeft (readJournalSlots orphan))
  expect "a divergent second FAT is refused for an otherwise valid journal"
    (isLeft (readJournalSlots (flipAt (secondFat + 16) journalCard)))
  expect "a file with two allocations but a partially owned last unit is refused"
    (isLeft (journal (slotA <> B.init slotB) >>= readJournalSlots))
  expect "a card without the journal is refused" (isLeft (readJournalSlots dcim))
  -- `replacement/settings_file/src/tests.rs` pins the same CRC.
  expect "an empty settings slot is the one the firmware reads"
    (B.drop 4092 (emptySlot (9000, 9064)) == B.pack [0xfa, 0xc8, 0x37, 0x39])
  traceFile <- either (ioError . userError) pure (cardFile "xm1trace.bin" (slotA <> slotB))
  settings <- either (ioError . userError) pure (renderSettingsCard geometry (files ++ [traceFile]) [folder])
  -- Clusters: root 2, ffsys.bin 3, ffboot.bin 4 to 28, xm1trace.bin 29 and 30, xm1set.bin 31 and 32.
  let dataSector = 2048 + 32 + 2 * 14744
      slots = (dataSector + 29 * 8, dataSector + 30 * 8)
      at lba count = B.take count (B.drop (fromIntegral lba * 512) settings)
  expect "the settings file's place is the one the layout gives"
    (readSettingsPlace settings == Right (SettingsPlace dataSector 3 31 8192 (2048 + 32) slots))
  expect "both settings slots are empty and carry their place"
    (at (fst slots) 4096 == emptySlot slots && at (snd slots) 4096 == emptySlot slots)
  expect "the directory entry and the FAT sector name the file"
    (B.take 11 (B.drop 96 (at dataSector 512)) == B.pack [88,77,49,83,69,84,32,32,66,73,78]
      && B.take 8 (B.drop (31 * 4) (at (2048 + 32 :: Int) 512)) == B.pack [32, 0, 0, 0, 0xff, 0xff, 0xff, 0x0f])
  expect "the settings file leaves the journal where it was" (readJournalSlots settings == Right (firstSlot, secondSlot))
  expect "a settings slot that is not empty is refused"
    (isLeft (readSettingsPlace (flipAt (fromIntegral (snd slots) * 512 + 100) settings)))
  expect "a card without the settings file has no place for it" (isLeft (readSettingsPlace journalCard))
  expect "a 16 MiB card is too small for FAT32" (isLeft (cardGeometry 32768))
  let ready = DeviceFacts "/dev/sdc" True 15126528 512 False
  expect "the reader card passes the guards" (checkDevice 15126528 ready == Right ())
  expect "a partition, another bus, a fixed disk, another size, 4K sectors or a mount stop"
    (all (isLeft . checkDevice 15126528)
      [ ready {deviceResolved = "/dev/sdc1"}, ready {deviceResolved = "/dev/mmcblk0"}, ready {deviceRemovable = False}
      , ready {deviceSectors = 15126527}, ready {deviceLogicalBlock = 4096}, ready {deviceMounted = True} ])
  putStrLn "sd-boot-card tests passed"
