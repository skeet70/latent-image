-- | The builder against FujiMod's recovery files: its comparison mode reproduces `ffboot.bin`
-- and `ffsys.bin` from the official DAT, and its production image differs from FujiMod's only in
-- the marker stub, the reset literal, the GPIO table word and the image-4 staging-read word.
-- Reads `$XM1_PRIVATE_DATA/firmware/{x-m1-1.50,fujimod-recovery-x-m1-1.50-9d934523}`.
module Main where

import BootCard (configBytes)
import Control.Monad (unless)
import qualified Data.ByteString as B
import FirmwareComponents (DecoderExecutable (..))
import SdRamImage
import System.Directory (createDirectory)
import System.Environment (getArgs, getEnv)
import System.FilePath ((</>))

expect :: String -> Bool -> IO ()
expect name ok = unless ok (ioError (userError ("failed: " ++ name)))

main :: IO ()
main = do
  [decoder] <- getArgs
  private <- getEnv "XM1_PRIVATE_DATA"
  scratch <- getEnv "TEST_TMPDIR"
  let fujimod = private </> "firmware/fujimod-recovery-x-m1-1.50-9d934523"
      work = scratch </> "work"
  createDirectory work
  official <- readOfficialDat (private </> "firmware/x-m1-1.50/FWUP0002.DAT")
  stub <- readMarkerStub (fujimod </> "ffboot.bin")
  ffboot <- B.readFile (fujimod </> "ffboot.bin")
  ffsys <- B.readFile (fujimod </> "ffsys.bin")
  admitted <- either (ioError . userError . refusalText) pure (admitInput (officialFirmware official) (officialFirmware official))
  comparison <- renderImage <$> composeSdRamImage (DecoderExecutable decoder) work (FujiModComparison stub) official admitted
  production <- renderImage <$> composeSdRamImage (DecoderExecutable decoder) work Production official admitted
  config <- configBytes <$> powerHoldSystemConfig official
  expect "comparison mode reproduces FujiMod's ffboot.bin" (comparison == ffboot)
  expect "the power-hold configuration reproduces FujiMod's ffsys.bin" (config == ffsys)
  let outsideStub = [offset | (offset,_,_) <- byteDifferences production ffboot, offset < 0x103000 || offset >= 0x1031d8]
  expect "production differs from FujiMod only in the marker mechanism" (outsideStub == [0x21,0x22,0x1cb8,0x6a97e8,0x6a97e9,0x6a97ea,0x6a97eb])
  expect "production holds no marker stub byte" (B.all (== 0) (B.take 0x1d8 (B.drop 0x103000 production)))
  putStrLn "sd-ram-image FujiMod self-check passed"
