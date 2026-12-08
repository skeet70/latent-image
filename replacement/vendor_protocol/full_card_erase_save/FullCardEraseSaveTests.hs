module Main (main) where

import Control.Exception (bracket)
import Control.Monad (forM_, unless)
import Data.Bits ((.&.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.List (sort)
import System.Directory (createDirectory, doesFileExist, getTemporaryDirectory, makeAbsolute, removeDirectoryRecursive, removeFile)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), exitFailure)
import System.FilePath ((</>), takeFileName)
import System.IO (hClose, openTempFile)
import System.Process (proc, readCreateProcessWithExitCode)

check :: String -> Bool -> IO ()
check label passed = unless passed (putStrLn ("FAIL: " ++ label) >> exitFailure)
runTool :: FilePath -> [String] -> IO String
runTool tool args = do
  (code, out, err) <- readCreateProcessWithExitCode (proc tool args) ""
  check (takeFileName tool ++ " " ++ unwords args ++ ": " ++ out ++ err) (code == ExitSuccess)
  pure out
withScratch :: (FilePath -> IO a) -> IO a
withScratch action = do
  temporary <- getTemporaryDirectory
  let acquire = do
        (root, handle) <- openTempFile temporary "full-card-erase-save"
        hClose handle
        removeFile root
        createDirectory root
        pure root
  bracket acquire removeDirectoryRecursive action

makeFrame :: FilePath -> FilePath -> Int -> Int -> IO ()
makeFrame ffmpeg path width height = do
  let scene = "testsrc2=size=" ++ show width ++ "x" ++ show height ++ ":rate=1"
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", scene,
         "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-threads", "1", path]
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-i", path, "-frames:v", "1", "-f", "null", "-"]
  pure ()

-- Independent conventional FAT16 BPB and allocation reader, not replacement
-- mount/catalog geometry. Only regular mtools-generated files are inputs.
data Geometry = Geometry { sectorBytes :: Int, clusterBytes :: Int, fatOffset :: Int,
  fatBytes :: Int, rootOffset :: Int, rootBytes :: Int, dataOffset :: Int, clusterCount :: Int } deriving (Eq, Show)
word :: B.ByteString -> Int -> Int
word bytes offset = fromIntegral (B.index bytes offset) + 256 * fromIntegral (B.index bytes (offset+1))
dword :: B.ByteString -> Int -> Int
dword bytes offset = word bytes offset + 65536 * word bytes (offset+2)
geometry :: B.ByteString -> Geometry
geometry bytes = Geometry bps (bps*spc) (reserved*bps) (spf*bps) (root*bps) (rootEntries*32) (first*bps) ((total-first) `div` spc)
  where
    bps = word bytes 11
    spc = fromIntegral (B.index bytes 13)
    reserved = word bytes 14
    spf = word bytes 22
    copies = fromIntegral (B.index bytes 16)
    rootEntries = word bytes 17
    total = if word bytes 19 /= 0 then word bytes 19 else dword bytes 32
    root = reserved + copies*spf
    first = root + (rootEntries*32 + bps-1) `div` bps
slice :: Int -> Int -> B.ByteString -> B.ByteString
slice offset count = B.take count . B.drop offset
fat :: Geometry -> B.ByteString -> B.ByteString
fat g = slice (fatOffset g) (fatBytes g)
allocated :: Geometry -> B.ByteString -> [Int]
allocated g table = [cluster | cluster <- [2..clusterCount g+1], word table (2*cluster) /= 0]
free :: Geometry -> B.ByteString -> [Int]
free g table = [cluster | cluster <- [2..clusterCount g+1], word table (2*cluster) == 0]
chain :: Geometry -> B.ByteString -> Int -> [Int]
chain g table start = go (clusterCount g) start
  where
    go remaining current
      | remaining <= 0 || current < 2 || current > clusterCount g+1 = error "invalid independent FAT16 chain"
      | next >= 0xfff8 = [current]
      | otherwise = current : go (remaining-1) next
      where next = word table (2*current)
clusterData :: Geometry -> B.ByteString -> Int -> B.ByteString
clusterData g bytes cluster = slice (dataOffset g + (cluster-2)*clusterBytes g) (clusterBytes g) bytes
entries :: B.ByteString -> [B.ByteString]
entries bytes
  | B.length bytes < 32 = []
  | otherwise = B.take 32 bytes : entries (B.drop 32 bytes)
active :: B.ByteString -> Bool
active entry = B.head entry /= 0 && B.head entry /= 0xe5 && B.index entry 11 /= 0x0f
findEntry :: String -> B.ByteString -> B.ByteString
findEntry name bytes = case [entry | entry <- entries bytes, active entry, B.take 11 entry == C.pack name] of
  [entry] -> entry
  _ -> error ("missing or duplicate independent short entry " ++ name)
firstCluster :: B.ByteString -> Int
firstCluster entry = word entry 26
entrySize :: B.ByteString -> Int
entrySize entry = dword entry 28
directory :: Geometry -> B.ByteString -> B.ByteString -> B.ByteString
directory g bytes entry = B.concat (map (clusterData g bytes) (chain g (fat g bytes) (firstCluster entry)))
rootDir :: Geometry -> B.ByteString -> B.ByteString
rootDir g = slice (rootOffset g) (rootBytes g)
photoDir :: Geometry -> B.ByteString -> B.ByteString
photoDir g bytes = directory g bytes (findEntry "100_FUJI   " (directory g bytes (findEntry "DCIM       " (rootDir g bytes))))
fileChain :: Geometry -> B.ByteString -> B.ByteString -> [Int]
fileChain g bytes = chain g (fat g bytes) . firstCluster
clustersFor :: Geometry -> Int -> Int
clustersFor g size = (size + clusterBytes g - 1) `div` clusterBytes g

header :: Int -> B.ByteString
header file = let first = B.pack [fromIntegral file,0,100,0] <> B.replicate 11 0x35
              in first <> B.singleton (negate (B.foldl' (+) 0 first))

-- Encode expected selector outputs independently from observed runtime words.
-- The fifth word is cluster bytes; the sixth is selector 36's cached
-- saturated free-byte result (still not Ready without catalog validity).
le32 :: Int -> B.ByteString
le32 value = B.pack [fromIntegral (value `div` (256^i)) | i <- [0..3 :: Int]]
capacityRow :: Geometry -> Int -> B.ByteString
capacityRow g count =
  B.concat (map le32 [bytes `mod` 0x100000000, bytes `div` 0x100000000, saturated, count, clusterBytes g, saturated])
  where
    bytes = count * clusterBytes g
    saturated = min bytes 0xffffffff

verifyCopies :: Geometry -> B.ByteString -> IO ()
verifyCopies g bytes = do
  check "same independent FAT16 BPB geometry" (geometry bytes == g)
  check "exact two mirrored FAT copies" (fat g bytes == slice (fatOffset g + fatBytes g) (fatBytes g) bytes)
verifyFiles :: FilePath -> FilePath -> FilePath -> FilePath -> String -> [(FilePath, FilePath)] -> IO ()
verifyFiles mdir mcopy root card label members = do
  listing <- runTool mdir ["-i",card,"-b","::/DCIM/100_FUJI"]
  check (label ++ ": exact independent JPEG directory listing") (sort (map takeFileName (lines listing)) == sort (map fst members))
  forM_ members $ \(name, source) -> do
    let destination = root </> (label ++ "-" ++ name)
    _ <- runTool mcopy ["-i",card,"::/DCIM/100_FUJI/" ++ name,destination]
    expected <- B.readFile source
    check (label ++ ": extracted exact " ++ name) . (== expected) =<< B.readFile destination
  let destination = root </> (label ++ "-FILL.BIN")
  _ <- runTool mcopy ["-i",card,"::/FILL.BIN",destination]
  filler <- B.readFile (root </> "filler.bin")
  check (label ++ ": extracted exact root FILL.BIN") . (== filler) =<< B.readFile destination

main :: IO ()
main = do
  [probe,mformat,mmd,mcopy,mdir,ffmpeg] <- getArgs >>= mapM makeAbsolute
  withScratch $ \root -> do
    let original = root </> "original.img"
        survivor = root </> "survivor.jpg"
        target = root </> "target.jpg"
        prepared = root </> "prepared.jpg"
        filler = root </> "filler.bin"
        zero = root </> "zero"
        backing = root </> "settings"
    makeFrame ffmpeg survivor 320 240
    makeFrame ffmpeg target 800 600
    makeFrame ffmpeg prepared 416 304
    newJpeg <- B.readFile prepared
    oldTarget <- B.readFile target
    _ <- runTool mformat ["-i",original,"-C","-t","256","-h","4","-n","32","-c","1","::"]
    _ <- runTool mmd ["-i",original,"::/DCIM"]
    _ <- runTool mmd ["-i",original,"::/DCIM/100_FUJI"]
    _ <- runTool mcopy ["-i",original,survivor,"::/DCIM/100_FUJI/DSCF0001.JPG"]
    _ <- runTool mcopy ["-i",original,target,"::/DCIM/100_FUJI/DSCF0002.JPG"]
    bare <- B.readFile original
    let g = geometry bare
        beforeFill = free g (fat g bare)
        needed = clustersFor g (B.length newJpeg)
    check "independent generated FAT16 with two mirrors, standard geometry" (sectorBytes g == 512 && B.index bare 16 == 2 && clusterCount g >= 4085 && clusterCount g < 65525 && dataOffset g + clusterCount g * clusterBytes g <= B.length bare)
    verifyCopies g bare
    check "larger erase target releases more clusters than prepared whole JPEG needs" (clustersFor g (B.length oldTarget) > needed && needed > 1)
    let fillerSize = length beforeFill * clusterBytes g
        fillerPattern = B.pack [fromIntegral ((i*73+31) `mod` (251::Int)) | i <- [0..4095]]
    B.writeFile filler (B.take fillerSize (B.concat (replicate ((fillerSize+4095) `div` 4096) fillerPattern)))
    _ <- runTool mcopy ["-i",original,filler,"::/FILL.BIN"]
    initial <- B.readFile original
    verifyCopies g initial
    let initialFat = fat g initial
        photos = photoDir g initial
        oldEntry = findEntry "DSCF0002JPG" photos
        oldChain = sort (fileChain g initial oldEntry)
        survivorChain = fileChain g initial (findEntry "DSCF0001JPG" photos)
        fillerChain = fileChain g initial (findEntry "FILL    BIN" (rootDir g initial))
        originals = [("DSCF0001.JPG",survivor),("DSCF0002.JPG",target)]
    check "all initial data clusters allocated; independent FILL.BIN consumes exactly the formerly free clusters" (null (free g initialFat) && sort fillerChain == beforeFill && length (allocated g initialFat) == clusterCount g)
    check "unprotected target and existing directory has free slots, so failure must be data-space" (B.index oldEntry 11 .&. 1 == 0 && length (filter (not . active) (entries photos)) >= 2 && length oldChain == clustersFor g (B.length oldTarget))
    putStrLn ("independent FAT16 initial full: data clusters=" ++ show (clusterCount g) ++ ", free=0, target=" ++ show (length oldChain) ++ ", whole JPEG needs=" ++ show needed ++ ", filler=" ++ show fillerSize ++ " bytes")
    B.writeFile zero B.empty
    B.writeFile backing (header 2 <> B.replicate 0x118 0)
    verifyFiles mdir mcopy root original "initial" originals
    forM_ [("leave",False),("confirm",True)] $ \(label,confirmed) -> do
      let input = root </> (label ++ "-input.img")
          output = root </> (label ++ "-output.img")
          retained = root </> (label ++ "-header")
          capacity = root </> (label ++ "-capacity")
          erasedFats = root </> (label ++ "-erased-fats")
      B.writeFile input initial
      putStr =<< runTool probe [label,input,prepared,backing,output,retained,capacity,erasedFats]
      observedCapacity <- B.readFile capacity
      let initialCount = length (free g initialFat)
      after <- B.readFile output
      verifyCopies g after
      let afterFat = fat g after
          newEntry = findEntry "DSCF0003JPG" (photoDir g after)
          stillSurvivor = fileChain g after (findEntry "DSCF0001JPG" (photoDir g after))
          stillFiller = fileChain g after (findEntry "FILL    BIN" (rootDir g after))
      check (label ++ ": exact unchanged non-target FAT entries including padding")
        (and [word initialFat (2*i) == word afterFat (2*i) | i <- [0..fatBytes g `div` 2 - 1], i `notElem` oldChain])
      check (label ++ ": unchanged survivor and filler chains") (stillSurvivor == survivorChain && stillFiller == fillerChain)
      if confirmed then do
        let newChain = sort (fileChain g after newEntry)
            remaining = free g afterFat
        check "only target's original clusters now used by next JPEG or freed" (all (`elem` oldChain) newChain && length newChain == needed && sort (newChain ++ remaining) == oldChain)
        check "confirmed data-space delta and complete new size" (entrySize newEntry == B.length newJpeg && length remaining == length oldChain - needed)
        verifyFiles mdir mcopy root output label [("DSCF0001.JPG",survivor),("DSCF0003.JPG",prepared)]
        putStrLn ("confirmed: freed net=" ++ show (length remaining) ++ ", exact new allocation=" ++ show needed ++ ", only former target clusters changed")
        intermediate <- B.readFile erasedFats
        let eraseFat = B.take (fatBytes g) intermediate
            eraseCount = length (free g eraseFat)
            finalCount = length remaining
            closeRow = capacityRow g finalCount
            failedRow = B.take 20 closeRow <> B.replicate 4 0xa5
        check "actual post-erase FAT mirrors agree independently" (B.length intermediate == 2 * fatBytes g && B.drop (fatBytes g) intermediate == eraseFat)
        check "post-erase only original target chain freed, all other FAT bytes unchanged"
          (free g eraseFat == oldChain && and [word initialFat (2*i) == word eraseFat (2*i) | i <- [0..fatBytes g `div` 2 - 1], i `notElem` oldChain])
        check "independent FAT count/byte sequence fixture: 0,75,46 clusters; 0,38400,23552 bytes; 512 bytes/cluster"
          (map (\count -> (count,count * clusterBytes g)) [initialCount,eraseCount,finalCount] == [(0,0),(75,38400),(46,23552)] && clusterBytes g == 512)
        check "actual selector LE bytes 5..9 and cached selector36 match independent scans; after refusal 5..9 stale and 36 sentinel unchanged"
          (observedCapacity == capacityRow g initialCount <> capacityRow g eraseCount <> closeRow <> failedRow)
        putStrLn "independent FAT scans and exact selector bytes matched 0 -> 75 -> 46 clusters, 0 -> 38400 -> 23552 bytes; separate failed refresh retained stale device words"
      else do
        check "unconfirmed terminal preflight retains all original FAT bytes and zero-size entry without a chain" (afterFat == initialFat && entrySize newEntry == 0 && firstCluster newEntry == 0)
        verifyFiles mdir mcopy root output label (originals ++ [("DSCF0003.JPG",zero)])
        putStrLn "unconfirmed: free=0, both FATs unchanged; partial catalog slot has zero bytes and no data clusters"
        check "control published only initial full capacity; no post-failure refresh" (observedCapacity == capacityRow g initialCount)
        check "control produced no erase snapshot" . not =<< doesFileExist erasedFats
      check (label ++ ": independently retained actual driver header") . (== header (if confirmed then 3 else 2)) =<< B.readFile retained
      check (label ++ ": untouched twin input") . (== initial) =<< B.readFile input
    check "original independently full image unchanged" . (== initial) =<< B.readFile original
    check "prior device-wide header/body input unchanged" . (== (header 2 <> B.replicate 0x118 0)) =<< B.readFile backing
