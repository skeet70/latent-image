-- | The declared strobe charge-done input of a FujiMod X-M1 run document.
--
-- Stock 1.50's trickle-charge poll @flash_poll_trickle_charge@ (@0x006b5e74@, image 4 bytes @0x6b5ea8..0x6b5ed4@)
-- reads @0xfff891d4@ (GPIO port 7) and, with descriptor @0x007cbc28@'s polarity word +4 = 0, reports the
-- capacitor charged when bit 2 reads 0. The canonical document holds port 7 at 0, so the poll sees "done" at once.
-- "Not done" holds bit 2 at 1 from reset: the level of a body whose capacitor is not charged, e.g. when the charger
-- start is refused.
module Emulation.StrobeCharge (StrobeCharge (..), strobeChargePort, strobeChargeBit, strobeChargeInput, strobeChargeName) where

import Data.Aeson (Value)
import Emulation.GpioInput (inputBit, setInputBit)

data StrobeCharge = ChargeDone | ChargeNotDone deriving (Eq, Show)

strobeChargePort :: Int
strobeChargePort = 7

strobeChargeBit :: Int
strobeChargeBit = 2

strobeChargeName :: StrobeCharge -> String
strobeChargeName ChargeDone = "strobe-charge-done"
strobeChargeName ChargeNotDone = "strobe-charge-not-done"

-- | The run document with the charge-done input at the given level. The document must read "done"; "done" returns
-- it unchanged and "not done" sets the bit.
strobeChargeInput :: StrobeCharge -> Value -> Either String Value
strobeChargeInput level document = do
  notDone <- inputBit strobeChargePort strobeChargeBit document
  if notDone
    then Left "strobe charge-done input already reads not done"
    else case level of
      ChargeDone -> Right document
      ChargeNotDone -> setInputBit strobeChargePort strobeChargeBit document
